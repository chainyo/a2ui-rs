use super::super::{Error, MAX_VALUE};
use super::{Anchor, CharSet, Node};

const LIMIT: usize = 4 * MAX_VALUE * MAX_VALUE;

#[derive(Clone, Default)]
struct Follow {
    chars: CharSet,
    assertion: bool,
}

impl Follow {
    fn prepend(&mut self, node: &Node) {
        if !node.nullable() {
            *self = Self::default();
        }
        node.first(&mut self.chars);
        self.assertion |= node.leading_assertion();
    }
}

struct Cost {
    work: usize,
    retries: usize,
    choices: usize,
    units: Option<usize>,
}

impl Cost {
    fn unit(count: usize) -> Self {
        Self {
            work: 1,
            retries: 1,
            choices: 1,
            units: Some(count),
        }
    }

    fn flush(&mut self, units: &mut usize) {
        if *units > 0 {
            self.work = self
                .work
                .saturating_add(self.retries.saturating_mul(*units / 16).max(1));
            *units = 0;
        }
    }

    fn sequence(items: &[Node], mut follow: Follow, inside_assertion: bool) -> Result<Self, Error> {
        let mut costs = Vec::new();
        for item in items.iter().rev() {
            costs.push(item.estimate(&follow, inside_assertion)?);
            follow.prepend(item);
        }
        let mut result = Self::unit(0);
        result.work = 0;
        let mut units = 0;
        for cost in costs.into_iter().rev() {
            if let Some(count) = cost.units {
                units += count;
                continue;
            }
            result.units = None;
            result.flush(&mut units);
            result.work = result
                .work
                .saturating_add(result.retries.saturating_mul(cost.work));
            result.retries = result.retries.saturating_mul(cost.retries);
            result.choices = result.choices.saturating_mul(cost.choices);
        }
        if result.units.is_some() {
            result.units = Some(units);
        }
        result.flush(&mut units);
        Ok(result)
    }

    fn alternatives(
        items: &[Node],
        follow: &Follow,
        inside_assertion: bool,
    ) -> Result<Self, Error> {
        let mut first = CharSet::default();
        let mut overlap = false;
        let mut empty = 0;
        for branch in items {
            let mut start = CharSet::default();
            branch.first(&mut start);
            overlap |= first.overlaps(&start);
            first.extend(start);
            empty += usize::from(branch.nullable());
        }
        let ambiguous = overlap
            || empty > 1
            || (empty == 1 && (follow.assertion || first.overlaps(&follow.chars)));
        let combine = if ambiguous {
            usize::saturating_add
        } else {
            usize::max
        };
        let mut result = Self {
            work: 0,
            retries: 0,
            choices: 0,
            units: (!ambiguous).then_some(0),
        };
        for branch in items {
            let cost = branch.estimate(follow, inside_assertion)?;
            result.work = combine(result.work, cost.work);
            result.retries = combine(result.retries, cost.retries);
            result.choices = combine(result.choices, cost.choices);
            result.units = result.units.zip(cost.units).map(|(a, b)| a + b);
        }
        Ok(result)
    }

    fn repeat(
        node: &Node,
        min: u32,
        max: Option<u32>,
        follow: &Follow,
        inside_assertion: bool,
    ) -> Result<Self, Error> {
        if max == Some(0) {
            return Ok(Self::unit(0));
        }
        let mut suffix = follow.clone();
        let repeated = max.is_none_or(|n| n > 1);
        if repeated {
            let mut first = CharSet::default();
            node.first(&mut first);
            if node.has_unbounded()
                || (node.nullable() && !first.0.is_empty())
                || (first.0.is_empty() && max.is_none_or(|n| n > 16))
            {
                return Err(Error::NestedQuantifier);
            }
            suffix.chars.extend(first);
            suffix.assertion |= node.leading_assertion();
        }
        let cost = node.estimate(&suffix, inside_assertion)?;
        let mut body = CharSet::default();
        node.consumed(&mut body);
        let retry = follow.assertion || body.overlaps(&follow.chars);
        let Some(n) = max else {
            if cost.retries > 1 || cost.choices > 1 {
                return Err(node.repeat_error());
            }
            return Ok(Self {
                work: MAX_VALUE.saturating_mul(cost.work),
                retries: if retry { MAX_VALUE } else { 1 },
                choices: if retry { 16 } else { 1 },
                units: None,
            });
        };
        let span = if retry {
            (n - min).saturating_add(1).min(4096) as usize
        } else {
            1
        };
        let body_retries = cost.retries.saturating_pow(n);
        let retries = span.saturating_mul(body_retries);
        let choices = span.saturating_mul(cost.choices.saturating_pow(n));
        let steps = if cost.retries > 1 {
            body_retries
        } else {
            (n as usize).min(MAX_VALUE)
        };
        let work = retries.max(cost.work.saturating_mul(steps));
        if repeated && (choices > MAX_VALUE || work > LIMIT) {
            return Err(node.repeat_error());
        }
        Ok(Self {
            work,
            retries,
            choices,
            units: if min == 1 && n == 1 { cost.units } else { None },
        })
    }
}

impl Node {
    pub(in super::super) fn validate(&self) -> Result<(), Error> {
        let cost = self.estimate(&Follow::default(), false)?;
        let starts = if self.anchored() { 1 } else { MAX_VALUE };
        if cost.choices > MAX_VALUE || cost.work.saturating_mul(starts) > LIMIT {
            return Err(Error::AdjacentOverlap);
        }
        Ok(())
    }

    fn leading_assertion(&self) -> bool {
        match self {
            Self::Lookahead { .. } => true,
            Self::Concat(items) => {
                for item in items {
                    if item.leading_assertion() {
                        return true;
                    }
                    if !item.nullable() {
                        break;
                    }
                }
                false
            }
            Self::Repeat { max: Some(0), .. } => false,
            _ => self.children().iter().any(Self::leading_assertion),
        }
    }

    fn anchored(&self) -> bool {
        match self {
            Self::Anchor(Anchor::Start) => true,
            Self::Concat(items) => items
                .iter()
                .find(|x| !matches!(x, Self::Empty))
                .is_some_and(Self::anchored),
            Self::Alternation(items) => items.iter().all(Self::anchored),
            Self::Repeat { node, min, .. } => *min > 0 && node.anchored(),
            _ => false,
        }
    }

    fn repeat_error(&self) -> Error {
        if matches!(self, Self::Alternation(_))
            || self
                .children()
                .iter()
                .any(|child| matches!(child.repeat_error(), Error::OverlappingAlternation))
        {
            Error::OverlappingAlternation
        } else {
            Error::NestedQuantifier
        }
    }

    fn estimate(&self, follow: &Follow, inside_assertion: bool) -> Result<Cost, Error> {
        match self {
            Self::Lookahead { node, .. } => {
                if inside_assertion {
                    return Err(Error::UnsupportedSyntax);
                }
                let cost = node.estimate(&Follow::default(), true)?;
                if cost.choices > MAX_VALUE {
                    return Err(Error::AdjacentOverlap);
                }
                Ok(Cost {
                    work: cost.work,
                    units: None,
                    ..Cost::unit(1)
                })
            }
            Self::Repeat { node, min, max, .. } => {
                Cost::repeat(node, *min, *max, follow, inside_assertion)
            }
            Self::Alternation(items) => Cost::alternatives(items, follow, inside_assertion),
            Self::Concat(items) => {
                check_neighbors(items)?;
                Cost::sequence(items, follow.clone(), inside_assertion)
            }
            _ => Ok(Cost::unit(1)),
        }
    }
}

#[derive(Default)]
struct Edge {
    unbounded: CharSet,
    bounded: CharSet,
}

impl Edge {
    fn collect(&mut self, node: &Node, trailing: bool, boundary: bool) {
        match node {
            Node::Repeat { max: Some(0), .. } | Node::Lookahead { .. } => {}
            Node::Repeat { node, .. } if boundary => self.collect(node, trailing, true),
            Node::Char(chars) if boundary => self.bounded.0.extend_from_slice(&chars.0),
            Node::Repeat {
                node, max: None, ..
            } => node.consumed(&mut self.unbounded),
            Node::Repeat {
                node,
                min,
                max: Some(max),
                ..
            } => self.collect(node, trailing, max - min > 64),
            Node::Concat(items) => {
                for i in 0..items.len() {
                    let child = &items[if trailing { items.len() - 1 - i } else { i }];
                    self.collect(child, trailing, boundary);
                    if !child.nullable() {
                        break;
                    }
                }
            }
            Node::Alternation(items) => {
                for child in items {
                    self.collect(child, trailing, boundary);
                }
            }
            _ => {}
        }
    }
}

fn check_neighbors(items: &[Node]) -> Result<(), Error> {
    let mut left = Edge::default();
    for item in items {
        let mut right = Edge::default();
        right.collect(item, false, false);
        if left.unbounded.overlaps(&right.unbounded)
            || left.unbounded.overlaps(&right.bounded)
            || left.bounded.overlaps(&right.unbounded)
        {
            return Err(Error::AdjacentOverlap);
        }
        if !item.nullable() {
            left = Edge::default();
        }
        left.collect(item, true, false);
    }
    Ok(())
}
