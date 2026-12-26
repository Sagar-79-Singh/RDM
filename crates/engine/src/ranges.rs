use crate::model::Segment;

pub const CHUNK: usize = 64 * 1024;
pub const MIN_STEAL: u64 = 256 * 1024;

pub fn initial(total: u64, connections: usize) -> Vec<Segment> {
    if total == 0 {
        return Vec::new();
    }
    let count = connections.max(1).min(total as usize).min(64);
    let base = total / count as u64;
    let remainder = total % count as u64;
    let mut start = 0;
    let mut result = Vec::with_capacity(count);
    for id in 0..count {
        let end = start + base + u64::from((id as u64) < remainder);
        result.push(Segment {
            id,
            start,
            end,
            next: start,
            owner: None,
        });
        start = end;
    }
    result
}

pub fn claim(segments: &mut [Segment], worker: usize) -> Option<usize> {
    if let Some(i) = segments
        .iter()
        .position(|s| s.owner == Some(worker) && s.remaining() > 0)
    {
        return Some(i);
    }
    if let Some(i) = segments
        .iter()
        .position(|s| s.owner.is_none() && s.remaining() > 0)
    {
        segments[i].owner = Some(worker);
        return Some(i);
    }
    None
}

pub fn steal(segments: &mut Vec<Segment>, worker: usize) -> Option<usize> {
    let (index, split) = segments
        .iter()
        .enumerate()
        .filter(|(_, s)| s.owner != Some(worker) && s.remaining() >= MIN_STEAL)
        .max_by_key(|(_, s)| s.remaining())
        .map(|(i, s)| (i, s.next + s.remaining() / 2))?;
    let end = segments[index].end;
    segments[index].end = split;
    let id = segments.iter().map(|s| s.id).max().unwrap_or(0) + 1;
    segments.push(Segment {
        id,
        start: split,
        end,
        next: split,
        owner: Some(worker),
    });
    Some(segments.len() - 1)
}

pub fn release(segments: &mut [Segment], worker: usize) {
    for s in segments {
        if s.owner == Some(worker) {
            s.owner = None;
        }
    }
}
pub fn downloaded(segments: &[Segment]) -> u64 {
    segments
        .iter()
        .map(|s| s.next.saturating_sub(s.start))
        .sum()
}
pub fn complete(segments: &[Segment]) -> bool {
    segments.iter().all(|s| s.remaining() == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_is_contiguous() {
        let s = initial(1_000_003, 16);
        assert_eq!(s.first().unwrap().start, 0);
        assert_eq!(s.last().unwrap().end, 1_000_003);
        assert!(s.windows(2).all(|w| w[0].end == w[1].start));
    }
    #[test]
    fn stealing_preserves_committed_bytes() {
        let mut s = initial(2_000_000, 1);
        s[0].owner = Some(0);
        s[0].next = 100_000;
        let i = steal(&mut s, 1).unwrap();
        assert_eq!(s[0].end, s[i].start);
        assert_eq!(s[i].end, 2_000_000);
        assert_eq!(downloaded(&s), 100_000);
        s[0].next = s[0].end;
        s[i].next = s[i].end;
        assert!(complete(&s));
        assert_eq!(downloaded(&s), 2_000_000);
    }
}
