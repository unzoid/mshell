//! Only a complete, ordinary mouse click in the same file list can be ours.
use super::Click;
use std::time::Duration;

pub(super) struct Hit<'a> {
    pub class: &'a str,
    pub inside_view: bool,
    pub editing: bool,
    pub busy: bool,
    pub captured_elsewhere: bool,
}

impl Hit<'_> {
    pub fn eligible(&self) -> bool {
        self.inside_view
            && !self.editing
            && !self.busy
            && !self.captured_elsewhere
            && matches!(
                self.class,
                "SysListView32" | "DirectUIHWND" | "SHELLDLL_DefView"
            )
    }
}

pub(super) fn consistent(item: bool, selected: bool, count: i32) -> bool {
    matches!(
        (item, selected, count),
        (true, true, 1..=512) | (false, false, 0)
    )
}

pub(super) fn physical(flags: u32, extra: usize) -> bool {
    // Windows marks mouse messages promoted from a pen or touch with MI_WP_SIGNATURE.
    flags == 0 && extra & 0xffff_ff00 != 0xff51_5700
}

/// How many times as far as Windows wants for a drag.
const FAR: u32 = 4;
/// How long a click may take, however far it goes.
const CLICK: Duration = Duration::from_millis(250);

/// What Windows still has to hear of a click that was held back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Owed {
    Down,
    Click,
}

/// Windows hears of the whole right click or of nothing. With only half of it, it takes the button
/// for held, and the mouse stays with the window below it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Gesture {
    #[default]
    None,
    Held {
        click: Click,
        threshold: (u32, u32),
    },
    /// It wasn't for a menu, and Windows gets it in a moment, where it began.
    Owed(Click, Owed),
}

#[derive(Debug, PartialEq)]
pub(super) enum Up {
    Pass,
    Ours(Click),
    /// Held back too, as it would come before the rest.
    Late,
}

impl Gesture {
    /// Whether to hold it back.
    pub fn down(&mut self, target: Option<(Click, (u32, u32))>) -> bool {
        if let Self::Owed(_, own) = self {
            // Two buttons down in a row, so the first one went up unseen.
            *own = Owed::Click;
            return false;
        }
        *self = target.map_or(Self::None, |(click, threshold)| Self::Held {
            click,
            threshold,
        });
        target.is_some()
    }

    /// Whether this ended it: it is a drag now, which Explorer does. A hand that is on its way
    /// moves during a click too, so a drag takes some time and distance.
    pub fn moved(&mut self, x: i32, y: i32, held: Duration) -> bool {
        let far = matches!(self, Self::Held { click, threshold }
            // Without icons there is nothing to drag.
            if click.view != click.target
                && (click.x.abs_diff(x) >= threshold.0 * FAR
                    || click.y.abs_diff(y) >= threshold.1 * FAR));
        far && held >= CLICK && self.give_back()
    }

    /// Another button, or the end. Whether there was something to give back.
    pub fn give_back(&mut self) -> bool {
        let Self::Held { click, .. } = *self else {
            return false;
        };
        *self = Self::Owed(click, Owed::Down);
        true
    }

    pub fn up(&mut self) -> Up {
        match std::mem::take(self) {
            Self::None => Up::Pass,
            Self::Held { click, .. } => Up::Ours(click),
            Self::Owed(click, _) => {
                *self = Self::Owed(click, Owed::Click);
                Up::Late
            }
        }
    }

    pub fn owed(&mut self) -> Option<(Click, Owed)> {
        let Self::Owed(click, own) = *self else {
            return None;
        };
        *self = Self::None;
        Some((click, own))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TARGET: Click = Click {
        front: 1,
        root: 1,
        view: 2,
        target: 3,
        pid: 4,
        desktop: false,
        x: -300,
        y: 150,
    };
    const LIMIT: (u32, u32) = (4, 4);
    const LONG: Duration = Duration::from_millis(400);

    fn held() -> Gesture {
        let mut own = Gesture::default();
        assert!(own.down(Some((TARGET, LIMIT))));
        own
    }

    #[test]
    fn windows_hears_all_of_a_click_or_nothing() {
        let mut own = held();
        assert!(!own.moved(-297, 153, LONG));
        assert_eq!(own.up(), Up::Ours(TARGET));
        assert_eq!((own.owed(), own.up()), (None, Up::Pass));

        // A drag: it gets the button, and hears itself that it goes up.
        let mut own = held();
        assert!(own.moved(-284, 150, LONG));
        assert!(!own.moved(-200, 150, LONG), "only once");
        assert_eq!(own.owed(), Some((TARGET, Owed::Down)));
        assert_eq!(own.up(), Up::Pass);

        // The button went up before Windows got it.
        let mut own = held();
        assert!(own.give_back());
        assert_eq!(own.up(), Up::Late);
        assert_eq!(
            (own.owed(), own),
            (Some((TARGET, Owed::Click)), Gesture::None)
        );

        // Somewhere else.
        let mut own = Gesture::default();
        assert!(!own.down(None));
        assert!(!own.moved(0, 0, LONG));
        assert_eq!((own.up(), own.owed()), (Up::Pass, None));
    }
    #[test]
    fn a_click_on_the_way_is_still_a_click() {
        let mut own = held();
        assert!(!own.moved(-100, 150, Duration::from_millis(80)), "quick");
        assert!(!own.moved(-290, 150, LONG), "a little");
        assert_eq!(own.up(), Up::Ours(TARGET));

        // The desktop without icons.
        let bare = Click {
            view: TARGET.target,
            ..TARGET
        };
        let mut own = Gesture::default();
        assert!(own.down(Some((bare, LIMIT))));
        assert!(!own.moved(900, 900, LONG));
        assert_eq!(own.up(), Up::Ours(bare));
    }
    #[test]
    fn edits_navigation_headers_and_address_bar_are_native() {
        let list = Hit {
            class: "DirectUIHWND",
            inside_view: true,
            editing: false,
            busy: false,
            captured_elsewhere: false,
        };
        for name in [
            "Edit",
            "RichEditD2DPT",
            "SysTreeView32",
            "SysHeader32",
            "ToolbarWindow32",
            "ComboBoxEx32",
        ] {
            assert!(
                !Hit {
                    class: name,
                    ..list
                }
                .eligible()
            );
        }
        assert!(
            !Hit {
                inside_view: false,
                ..list
            }
            .eligible()
        );
        assert!(
            !Hit {
                editing: true,
                ..list
            }
            .eligible()
        );
        assert!(!Hit { busy: true, ..list }.eligible());
        assert!(
            !Hit {
                captured_elsewhere: true,
                ..list
            }
            .eligible()
        );
        assert!(list.eligible());
        assert!(
            Hit {
                class: "SysListView32",
                ..list
            }
            .eligible()
        );
    }
    #[test]
    fn wait_for_explorers_selection_or_fall_back() {
        assert!(consistent(true, true, 1));
        assert!(consistent(true, true, 5));
        assert!(consistent(false, false, 0));
        assert!(!consistent(false, false, 2));
        assert!(!consistent(true, false, 1));
        assert!(!consistent(true, true, 0));
        assert!(!consistent(true, true, 513));
    }
    #[test]
    fn mouse_only() {
        assert!(physical(0, 0));
        assert!(!physical(0, 0xff51_5701), "pen");
        assert!(!physical(0, 0xff51_5780), "touch");
        assert!(!physical(1, 0), "injected");
    }
}
