//! Only a complete, ordinary mouse click in the same file list can be ours.
use super::Click;

pub(super) fn listen(shell: bool, ordinary: bool, covered: bool) -> bool {
    shell && ordinary && !covered
}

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

#[derive(Default)]
pub(super) struct Gesture(Option<Click>);

impl Gesture {
    pub fn down(&mut self, target: Option<Click>, modified: bool) {
        self.0 = target.filter(|_| !modified);
    }

    pub fn moved(&mut self, x: i32, y: i32, threshold: (u32, u32)) {
        if self
            .0
            .is_some_and(|p| p.x.abs_diff(x) >= threshold.0 || p.y.abs_diff(y) >= threshold.1)
        {
            self.0 = None;
        }
    }

    pub fn up(
        &mut self,
        target: Option<Click>,
        modified: bool,
        threshold: (u32, u32),
    ) -> Option<Click> {
        let Some(end) = target else {
            self.0 = None;
            return None;
        };
        self.moved(end.x, end.y, threshold);
        let start = self.0.take()?;
        (!modified
            && start.root == end.root
            && start.view == end.view
            && start.pid == end.pid
            && start.target == end.target)
            .then_some(end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TARGET: Click = Click {
        root: 1,
        view: 2,
        target: 3,
        pid: 4,
        desktop: false,
        x: -300,
        y: 150,
    };
    const LIMIT: (u32, u32) = (4, 4);

    #[test]
    fn only_a_foreground_shell_at_normal_integrity() {
        assert!(listen(true, true, false));
        assert!(!listen(true, false, false), "elevated");
        assert!(!listen(true, true, true), "fullscreen Explorer");
        assert!(!listen(false, true, true), "game");
        assert!(!listen(false, true, false), "unfocused Explorer");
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
        let mut g = Gesture::default();
        assert!(
            g.up(Some(TARGET), false, LIMIT).is_none(),
            "no down on focus change"
        );
        assert!(
            g.up(None, false, LIMIT).is_none(),
            "menu key and Shift+F10 have no mouse pair"
        );
    }
    #[test]
    fn drags_stay_native_even_if_the_pointer_returns() {
        let mut g = Gesture::default();
        g.down(Some(TARGET), false);
        g.moved(-304, 150, LIMIT);
        assert!(g.up(Some(TARGET), false, LIMIT).is_none());
        g.down(Some(TARGET), false);
        assert!(
            g.up(Some(Click { y: 160, ..TARGET }), false, LIMIT)
                .is_none()
        );
    }
    #[test]
    fn shift_on_either_edge_or_a_different_target_passes() {
        let mut g = Gesture::default();
        for (down, up) in [(true, false), (false, true), (true, true)] {
            g.down(Some(TARGET), down);
            assert!(g.up(Some(TARGET), up, LIMIT).is_none());
        }
        for other in [
            None,
            Some(Click { root: 5, ..TARGET }),
            Some(Click { view: 5, ..TARGET }),
            Some(Click {
                target: 5,
                ..TARGET
            }),
        ] {
            g.down(Some(TARGET), false);
            assert!(g.up(other, false, LIMIT).is_none());
        }
        for desktop in [false, true] {
            let target = Some(Click { desktop, ..TARGET });
            g.down(target, false);
            assert!(g.up(target, false, LIMIT).is_some());
            assert!(g.up(target, false, LIMIT).is_none());
        }
    }
}
