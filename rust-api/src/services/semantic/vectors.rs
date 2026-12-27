//! Vectors as they're stored and compared: one signed byte per dimension, all of length 1, so the
//! sum of products is how alike two texts are. Everything of a transcript is one run of bytes.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Bytes a vector of `values` is stored as; None when it has no direction.
pub fn pack(values: &[f32]) -> Option<Vec<i8>> {
    let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    if !length.is_finite() || length <= 0.0 {
        return None;
    }
    Some(values.iter().map(|v| (v / length * 127.0).round() as i8).collect())
}

/// The stored form of the vectors of one transcript, in order.
pub fn to_bytes(vectors: &[Vec<i8>]) -> Vec<u8> {
    vectors.iter().flatten().map(|v| *v as u8).collect()
}

/// The one vector closest to all of a transcript's, stored like one of them. Empty when there are none.
pub fn centre(vectors: &[u8], dimensions: usize) -> Vec<u8> {
    let mut sum = vec![0.0f32; dimensions];
    for v in vectors.chunks_exact(dimensions.max(1)) {
        sum.iter_mut().zip(v).for_each(|(s, v)| *s += f32::from(*v as i8));
    }
    pack(&sum).map(|v| to_bytes(&[v])).unwrap_or_default()
}

/// About the cosine of the angle between two packed vectors.
fn likeness(query: &[i8], stored: &[u8]) -> f32 {
    let sum: i32 = query.iter().zip(stored).map(|(a, b)| i32::from(*a) * i32::from(*b as i8)).sum();
    sum as f32 / (127.0 * 127.0)
}

/// A passage and how alike it is to what was looked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub transcript_id: i32,
    /// Counted from 0 within the transcript.
    pub passage: usize,
    pub likeness: f32,
}

impl Eq for Hit {}

impl Ord for Hit {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.likeness.total_cmp(&other.likeness).then_with(|| (other.transcript_id, other.passage).cmp(&(self.transcript_id, self.passage)))
    }
}

impl PartialOrd for Hit {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Keeps the best passages while transcripts go by, so none of their vectors stay in memory.
pub struct Best {
    query: Vec<i8>,
    keep: usize,
    /// At most this many of one transcript.
    each: usize,
    found: BinaryHeap<Reverse<Hit>>,
}

impl Best {
    pub fn new(query: Vec<i8>, keep: usize, each: usize) -> Self {
        Self { query, keep, each, found: BinaryHeap::new() }
    }

    pub fn look_through(&mut self, transcript_id: i32, vectors: &[u8]) {
        let mut own: Vec<Hit> = vectors
            .chunks_exact(self.query.len().max(1))
            .enumerate()
            .map(|(passage, v)| Hit { transcript_id, passage, likeness: likeness(&self.query, v) })
            .collect();
        if own.len() > self.each {
            own.select_nth_unstable_by(self.each, |a, b| b.cmp(a));
            own.truncate(self.each);
        }
        for hit in own {
            if self.found.len() < self.keep {
                self.found.push(Reverse(hit));
            } else if self.found.peek().is_some_and(|worst| hit > worst.0) {
                self.found.pop();
                self.found.push(Reverse(hit));
            }
        }
    }

    /// Best first.
    pub fn hits(self) -> Vec<Hit> {
        self.found.into_sorted_vec().into_iter().map(|h| h.0).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(values: &[f32]) -> Vec<i8> {
        pack(values).unwrap()
    }

    #[test]
    fn packing_keeps_the_direction() {
        assert_eq!(packed(&[3.0, 0.0, -4.0]), [76, 0, -102]);
        assert_eq!(pack(&[0.0, 0.0]), None);
        assert_eq!(pack(&[f32::NAN, 1.0]), None);
        let v = packed(&[0.3, -0.5, 0.8]);
        assert!((likeness(&v, &to_bytes(&[v.clone()])) - 1.0).abs() < 0.02);
        let back = packed(&[-0.3, 0.5, -0.8]);
        assert!((likeness(&v, &to_bytes(&[back])) + 1.0).abs() < 0.02);
    }

    #[test]
    fn a_transcript_has_a_centre() {
        let all = to_bytes(&[packed(&[1.0, 0.0]), packed(&[0.0, 1.0])]);
        assert_eq!(centre(&all, 2), to_bytes(&[packed(&[1.0, 1.0])]));
        assert!(centre(&[], 0).is_empty() && centre(&[], 2).is_empty());
    }

    #[test]
    fn the_best_passages_are_kept_but_not_too_many_of_one_transcript() {
        let mut best = Best::new(packed(&[1.0, 0.0]), 3, 2);
        best.look_through(1, &to_bytes(&[packed(&[1.0, 0.1]), packed(&[1.0, 0.2]), packed(&[1.0, 0.3])]));
        best.look_through(2, &to_bytes(&[packed(&[0.0, 1.0]), packed(&[1.0, 0.0])]));
        best.look_through(3, &[]);
        let hits: Vec<(i32, usize)> = best.hits().iter().map(|h| (h.transcript_id, h.passage)).collect();
        assert_eq!(hits, [(2, 1), (1, 0), (1, 1)]);
    }
}
