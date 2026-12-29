//! Where a dropped display ends up: against the others, never over them.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    fn overlaps(&self, other: &Rect) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }
}

/// The top left corner of everything.
pub fn origin(rects: impl Iterator<Item = Rect> + Clone) -> (i32, i32) {
    let x = rects.clone().map(|r| r.x).min().unwrap_or(0);
    let y = rects.map(|r| r.y).min().unwrap_or(0);
    (x, y)
}

/// The place nearest to `dropped` that shares an edge with one of `others`
/// without overlapping any of them.
pub fn snap(dropped: Rect, others: &[Rect]) -> Rect {
    let distance = |r: &Rect| {
        let (dx, dy) = ((r.x - dropped.x) as i64, (r.y - dropped.y) as i64);
        dx * dx + dy * dy
    };
    // Keeps the sliding coordinate within touching range, and lines the edges
    // up when they're nearly level.
    let slide = |wanted: i32, length: i32, start: i32, span: i32| {
        let near = span.max(length) / 10;
        let wanted = wanted.clamp(start - length + 1, start + span - 1);
        if (wanted - start).abs() <= near {
            start
        } else if (wanted + length - (start + span)).abs() <= near {
            start + span - length
        } else {
            wanted
        }
    };
    others
        .iter()
        .flat_map(|other| {
            let y = slide(dropped.y, dropped.height, other.y, other.height);
            let x = slide(dropped.x, dropped.width, other.x, other.width);
            [
                Rect {
                    x: other.x - dropped.width,
                    y,
                    ..dropped
                },
                Rect {
                    x: other.x + other.width,
                    y,
                    ..dropped
                },
                Rect {
                    x,
                    y: other.y - dropped.height,
                    ..dropped
                },
                Rect {
                    x,
                    y: other.y + other.height,
                    ..dropped
                },
            ]
        })
        .filter(|place| !others.iter().any(|other| place.overlaps(other)))
        .min_by_key(distance)
        .unwrap_or(dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn rect(x: i32, y: i32) -> Rect {
        Rect {
            x,
            y,
            width: 1920,
            height: 1080,
        }
    }

    #[test]
    fn a_dropped_display_sits_against_the_nearest_edge() {
        let others = [rect(0, 0)];
        assert_eq!(snap(rect(2500, 40), &others), rect(1920, 0));
        assert_eq!(snap(rect(-2100, 500), &others), rect(-1920, 500));
        assert_eq!(snap(rect(300, 900), &others), rect(300, 1080));
    }

    #[test]
    fn it_never_lands_on_another_display() {
        let others = [rect(0, 0), rect(1920, 0)];
        let placed = snap(rect(1800, 10), &others);
        assert!(others.iter().all(|other| !placed.overlaps(other)));
    }
}
