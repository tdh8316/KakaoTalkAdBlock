//! All rectangles must come from the same snapshot in physical screen pixels.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    /// Reject dimensions that cannot be represented as positive Win32 sizes.
    pub fn is_valid(self) -> bool {
        self.dimensions().is_some()
    }

    fn dimensions(self) -> Option<(u64, u64)> {
        let w = self.right.checked_sub(self.left)?;
        let h = self.bottom.checked_sub(self.top)?;
        (w > 0 && h > 0).then_some((w as u64, h as u64))
    }

    pub(crate) fn contains(self, other: Self) -> bool {
        self.left <= other.left
            && self.top <= other.top
            && self.right >= other.right
            && self.bottom >= other.bottom
    }
}

/// A profile must supply every limit. The height cap includes padding and the bottom gap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BottomBand {
    pub min_width_percent: u32,
    pub max_height_percent: u32,
    pub max_gap_dip: u32,
    pub min_content_dip: u32,
    pub padding_dip: u32,
}

/// Return the remaining height only if the entire known content stays visible.
/// Geometry alone cannot establish that a window contains an ad.
pub fn visible_height(
    main: Rect,
    ad: Rect,
    content: Rect,
    dpi: u32,
    limits: BottomBand,
) -> Option<u32> {
    let (width, height) = main.dimensions()?;
    let (ad_width, ad_height) = ad.dimensions()?;
    if dpi == 0
        || !(1..=100).contains(&limits.min_width_percent)
        || !(1..100).contains(&limits.max_height_percent)
        || limits.min_content_dip == 0
        || !content.is_valid()
        || !main.contains(ad)
        || !main.contains(content)
    {
        return None;
    }

    // Compare ratios exactly. Round only the padding, towards the content.
    const BASE_DPI: u64 = 96;
    let scaled = |dip: u32| u64::from(dip) * u64::from(dpi);
    let gap = u64::from(main.bottom.abs_diff(ad.bottom));
    if gap * BASE_DPI > scaled(limits.max_gap_dip)
        || ad_width * 100 < width * u64::from(limits.min_width_percent)
    {
        return None;
    }

    let removed = gap + ad_height + scaled(limits.padding_dip).div_ceil(BASE_DPI);
    let visible = height.checked_sub(removed)?;
    let content_end = u64::from(content.bottom.abs_diff(main.top));
    if visible < content_end
        || visible * BASE_DPI < scaled(limits.min_content_dip)
        || removed * 100 > height * u64::from(limits.max_height_percent)
    {
        return None;
    }
    u32::try_from(visible).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    // Synthetic layout spanning the screen origin, including a 4 px bottom gap.
    const MAIN: Rect = rect(-200, -300, 200, 500);
    const AD: Rect = rect(-180, 350, 180, 496);
    const CONTENT: Rect = rect(-190, -280, 190, 342);
    const LIMITS: BottomBand = BottomBand {
        min_width_percent: 90,
        max_height_percent: 20,
        max_gap_dip: 4,
        min_content_dip: 320,
        padding_dip: 4,
    };

    #[test]
    fn measures_again_from_current_dpi_across_monitors() {
        for (dpi, expected) in [(96, 646), (120, 645), (144, 644), (192, 642)] {
            assert_eq!(
                visible_height(MAIN, AD, CONTENT, dpi, LIMITS),
                Some(expected)
            );
        }
        let limits = BottomBand {
            padding_dip: 1,
            ..LIMITS
        };
        assert_eq!(visible_height(MAIN, AD, CONTENT, 120, limits), Some(648));
    }

    #[test]
    fn rejects_small_width_large_gap_and_excessive_total_crop() {
        for ad in [
            Rect { right: 179, ..AD },
            Rect { bottom: 495, ..AD },
            Rect { top: 343, ..AD },
        ] {
            let shorter = Rect {
                bottom: 330,
                ..CONTENT
            };
            assert_eq!(visible_height(MAIN, ad, shorter, 96, LIMITS), None);
        }
    }

    #[test]
    fn never_removes_content_even_if_only_padding_overlaps() {
        for bottom in [347, 350, 351] {
            let content = Rect { bottom, ..CONTENT };
            assert_eq!(visible_height(MAIN, AD, content, 96, LIMITS), None);
        }
        let touching = Rect {
            bottom: 346,
            ..CONTENT
        };
        assert_eq!(visible_height(MAIN, AD, touching, 96, LIMITS), Some(646));
    }

    #[test]
    fn requires_minimum_remaining_height_and_respects_exact_limit() {
        let exact = BottomBand {
            min_content_dip: 321,
            ..LIMITS
        };
        let too_tall = BottomBand {
            min_content_dip: 322,
            ..LIMITS
        };
        assert_eq!(visible_height(MAIN, AD, CONTENT, 192, exact), Some(642));
        assert_eq!(visible_height(MAIN, AD, CONTENT, 192, too_tall), None);
    }

    #[test]
    fn requires_valid_contained_rectangles() {
        let outside = Rect { left: -201, ..AD };
        let empty = Rect {
            right: AD.left,
            ..AD
        };
        let inverted = Rect {
            top: CONTENT.bottom + 1,
            ..CONTENT
        };
        assert_eq!(visible_height(MAIN, outside, CONTENT, 96, LIMITS), None);
        assert_eq!(visible_height(MAIN, empty, CONTENT, 96, LIMITS), None);
        assert_eq!(visible_height(MAIN, AD, inverted, 96, LIMITS), None);
        let content = Rect {
            top: -301,
            ..CONTENT
        };
        assert_eq!(visible_height(MAIN, AD, content, 96, LIMITS), None);
    }

    #[test]
    fn rejects_unknown_dpi_invalid_limits_and_arithmetic_extremes() {
        assert_eq!(visible_height(MAIN, AD, CONTENT, 0, LIMITS), None);
        for limits in [
            BottomBand {
                min_width_percent: 0,
                ..LIMITS
            },
            BottomBand {
                max_height_percent: 100,
                ..LIMITS
            },
            BottomBand {
                min_content_dip: 0,
                ..LIMITS
            },
        ] {
            assert_eq!(visible_height(MAIN, AD, CONTENT, 96, limits), None);
        }
        let huge = rect(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
        assert!(!huge.is_valid());
        assert_eq!(visible_height(huge, AD, CONTENT, 96, LIMITS), None);
        let padded = BottomBand {
            padding_dip: u32::MAX,
            ..LIMITS
        };
        assert_eq!(visible_height(MAIN, AD, CONTENT, u32::MAX, padded), None);
    }
}
