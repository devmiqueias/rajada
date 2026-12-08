use serde::{Deserialize, Serialize};

/// Menor trecho que vale uma conexão própria.
pub const MIN_SEGMENT: u64 = 256 * 1024;

/// Trecho `[start, end)` do arquivo, com `done` bytes já gravados a partir de `start`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub start: u64,
    pub end: u64,
    pub done: u64,
}

impl Segment {
    pub fn cursor(&self) -> u64 {
        self.start + self.done
    }

    pub fn remaining(&self) -> u64 {
        self.end.saturating_sub(self.cursor())
    }

    pub fn is_complete(&self) -> bool {
        self.remaining() == 0
    }
}

/// Divide `size` bytes em até `parts` trechos de tamanho quase igual.
pub fn plan(size: u64, parts: usize, min_segment: u64) -> Vec<Segment> {
    if size == 0 {
        return Vec::new();
    }
    let max_parts = (size / min_segment.max(1)).max(1);
    let parts = (parts.max(1) as u64).min(max_parts);
    let (base, extra) = (size / parts, size % parts);
    let mut start = 0;
    (0..parts)
        .map(|i| {
            let len = base + u64::from(i < extra);
            let seg = Segment {
                start,
                end: start + len,
                done: 0,
            };
            start += len;
            seg
        })
        .collect()
}

/// Corta ao meio o trecho com mais bytes faltando. Devolve a nova tabela e o
/// índice do trecho novo, ou `None` se nenhum trecho é grande o bastante.
pub fn split_largest(segments: &[Segment], min_segment: u64) -> Option<(Vec<Segment>, usize)> {
    let (idx, seg) = segments
        .iter()
        .enumerate()
        .filter(|(_, s)| s.remaining() >= 2 * min_segment)
        .max_by_key(|(_, s)| s.remaining())?;
    let mid = seg.cursor() + seg.remaining() / 2;
    let mut next = segments.to_vec();
    next[idx].end = mid;
    next.push(Segment {
        start: mid,
        end: seg.end,
        done: 0,
    });
    Some((next, segments.len()))
}

/// `true` se os trechos cobrem `[0, size)` exatamente, sem buracos nem sobreposição,
/// e nenhum afirma ter mais bytes prontos do que o próprio tamanho.
pub fn segments_tile(segments: &[Segment], size: u64) -> bool {
    let mut sorted: Vec<&Segment> = segments.iter().collect();
    sorted.sort_by_key(|s| s.start);
    let mut expected_start = 0;
    for seg in sorted {
        if seg.start != expected_start || seg.end <= seg.start || seg.done > seg.end - seg.start {
            return false;
        }
        expected_start = seg.end;
    }
    expected_start == size && size > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_accepts_valid_tables_in_any_order() {
        let segs = vec![
            Segment {
                start: 500,
                end: 1000,
                done: 10,
            },
            Segment {
                start: 0,
                end: 500,
                done: 500,
            },
        ];
        assert!(segments_tile(&segs, 1000));
    }

    #[test]
    fn tile_rejects_gaps_overlaps_overshoot_and_wrong_size() {
        let gap = [
            Segment {
                start: 0,
                end: 400,
                done: 0,
            },
            Segment {
                start: 500,
                end: 1000,
                done: 0,
            },
        ];
        let overlap = [
            Segment {
                start: 0,
                end: 600,
                done: 0,
            },
            Segment {
                start: 500,
                end: 1000,
                done: 0,
            },
        ];
        let overshoot = [Segment {
            start: 0,
            end: 1000,
            done: 1001,
        }];
        let empty_seg = [
            Segment {
                start: 0,
                end: 0,
                done: 0,
            },
            Segment {
                start: 0,
                end: 1000,
                done: 0,
            },
        ];
        assert!(!segments_tile(&gap, 1000));
        assert!(!segments_tile(&overlap, 1000));
        assert!(!segments_tile(&overshoot, 1000));
        assert!(!segments_tile(&empty_seg, 1000));
        assert!(!segments_tile(
            &[Segment {
                start: 0,
                end: 900,
                done: 0
            }],
            1000
        ));
        assert!(!segments_tile(&[], 0));
    }

    #[test]
    fn plan_covers_whole_file_without_gaps() {
        let segs = plan(10_000_003, 8, 1000);
        assert_eq!(segs.len(), 8);
        assert_eq!(segs[0].start, 0);
        assert_eq!(segs.last().unwrap().end, 10_000_003);
        assert!(segs.windows(2).all(|w| w[0].end == w[1].start));
    }

    #[test]
    fn plan_limits_parts_for_small_files() {
        assert_eq!(plan(1500, 8, 1000).len(), 1);
        assert!(plan(0, 8, 1000).is_empty());
    }

    #[test]
    fn split_largest_halves_remaining_bytes_of_biggest_segment() {
        let segs = vec![
            Segment {
                start: 0,
                end: 1000,
                done: 1000,
            },
            Segment {
                start: 1000,
                end: 9000,
                done: 2000,
            },
        ];
        let (next, idx) = split_largest(&segs, 100).unwrap();
        assert_eq!(idx, 2);
        assert_eq!(
            next[1],
            Segment {
                start: 1000,
                end: 6000,
                done: 2000
            }
        );
        assert_eq!(
            next[2],
            Segment {
                start: 6000,
                end: 9000,
                done: 0
            }
        );
        assert_eq!(segs[1].end, 9000, "tabela original intacta");
    }

    #[test]
    fn split_largest_refuses_tiny_segments() {
        let segs = vec![Segment {
            start: 0,
            end: 150,
            done: 0,
        }];
        assert!(split_largest(&segs, 100).is_none());
    }
}
