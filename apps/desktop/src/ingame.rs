//! The in-game overlay's pure half (#710, today's `desktop/overlay.ts`): which corner, and where the window goes in a
//! display's work area. The window itself is `views/ingame.rs`.
/// The window's size: room for about eight people; the rest of it is see-through and takes no clicks.
pub const SIZE: (f32, f32) = (240., 360.);
/// The gap to the work area's edge.
pub const MARGIN: f32 = 16.;
/// The overlay's own hotkey while none is set (it only exists while the overlay shows).
pub const DEFAULT_HOTKEY: &str = "CommandOrControl+Shift+O";

/// Where on the main display the overlay sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Corner {
    #[default]
    /// The top left.
    TopLeft,
    /// The top right.
    TopRight,
    /// The bottom left.
    BottomLeft,
    /// The bottom right.
    BottomRight,
}

impl Corner {
    /// The four, in the picker's order.
    pub const ALL: [Self; 4] = [Self::TopLeft, Self::TopRight, Self::BottomLeft, Self::BottomRight];

    /// The key kept in settings.json.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left",
            Self::TopRight => "top-right",
            Self::BottomLeft => "bottom-left",
            Self::BottomRight => "bottom-right",
        }
    }

    /// A saved key; anything else is top left (as today).
    #[must_use]
    pub fn from_key(k: &str) -> Self {
        Self::ALL.into_iter().find(|c| c.key() == k).unwrap_or_default()
    }

    /// What the picker says.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top left",
            Self::TopRight => "Top right",
            Self::BottomLeft => "Bottom left",
            Self::BottomRight => "Bottom right",
        }
    }
}

/// Where the overlay's top-left goes in `area` (`x, y, width, height`): the corner, kept inside the area.
#[must_use]
pub fn place(corner: Corner, area: (f32, f32, f32, f32)) -> (f32, f32) {
    let (x, y, w, h) = area;
    let right = matches!(corner, Corner::TopRight | Corner::BottomRight);
    let bottom = matches!(corner, Corner::BottomLeft | Corner::BottomRight);
    let px = if right { x + w - SIZE.0 - MARGIN } else { x + MARGIN };
    let py = if bottom { y + h - SIZE.1 - MARGIN } else { y + MARGIN };
    // a work area smaller than the window (a tiny screen) still starts inside it
    (px.max(x), py.max(y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_corner_sits_a_margin_inside_the_work_area() {
        let area = (0., 0., 1920., 1040.); // the taskbar's 40 px is not in it
        assert_eq!(place(Corner::TopLeft, area), (16., 16.));
        assert_eq!(place(Corner::TopRight, area), (1920. - 240. - 16., 16.));
        assert_eq!(place(Corner::BottomLeft, area), (16., 1040. - 360. - 16.));
        assert_eq!(place(Corner::BottomRight, area), (1664., 664.));
        // a second display to the right starts at its own x
        assert_eq!(place(Corner::TopLeft, (1920., 0., 1280., 720.)), (1936., 16.));
        assert_eq!(
            place(Corner::BottomRight, (0., 0., 200., 300.)),
            (0., 0.),
            "never off the area"
        );
    }

    #[test]
    fn the_corner_is_kept_by_name_and_an_unknown_one_is_top_left() {
        assert_eq!(Corner::BottomRight.key(), "bottom-right");
        assert_eq!(Corner::from_key("top-right"), Corner::TopRight);
        assert_eq!(Corner::from_key("middle"), Corner::TopLeft);
    }
}
