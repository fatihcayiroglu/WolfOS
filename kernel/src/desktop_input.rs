//! WolfDesktop input routing (P5): turns raw pointer, button, wheel and key
//! events into deliveries for one window, on top of the compositor's hit
//! test and focus.
//!
//! - The pointer is clamped to the screen.
//! - A button press focuses and raises the window under the pointer and
//!   captures the pointer for it: until every button is up, moves and
//!   releases go to that window, also outside it.
//! - With the move key held, a primary press over a window drags it instead;
//!   nothing is delivered while dragging.
//! - Keys go to the focused window. The move key itself is not delivered.
//! - Coordinates in deliveries are window-local.
//!
//! Allocation-free and pure: devices feed it, the desktop consumes it.

#[cfg(test)]
#[path = "compositor.rs"]
pub mod compositor;
#[cfg(not(test))]
use crate::compositor;

use compositor::{Compositor, Error, MAX_OFFSET};

pub const PRIMARY: u8 = 1;
pub const BUTTONS: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// An absolute pointer position, as from a tablet.
    PointerTo {
        x: i32,
        y: i32,
    },
    /// A relative motion, as from a mouse. Only the desktop's mouse
    /// path sends one; the smokes point with a tablet.
    #[cfg(any(test, wolfos_desktop))]
    PointerBy {
        dx: i32,
        dy: i32,
    },
    /// Buttons are bits 0..8; `PRIMARY` is bit 0.
    Button {
        button: u8,
        down: bool,
    },
    /// Steps of a wheel, positive towards the user. Only the desktop's
    /// mouse path sends them.
    #[cfg(any(test, wolfos_desktop))]
    Wheel {
        dy: i32,
    },
    /// A key with its device-independent code. `move_key` is the code of
    /// the key that turns a primary press into a window drag.
    Key {
        code: u32,
        down: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Pointer {
        id: u32,
        x: i32,
        y: i32,
        buttons: u8,
    },
    Button {
        id: u32,
        x: i32,
        y: i32,
        button: u8,
        down: bool,
    },
    #[cfg(any(test, wolfos_desktop))]
    Wheel {
        id: u32,
        x: i32,
        y: i32,
        dy: i32,
    },
    Key {
        id: u32,
        code: u32,
        down: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Drag {
    id: u32,
    /// Pointer position minus the window's corner when the drag started.
    grab_x: i32,
    grab_y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteError {
    InvalidButton,
    Compositor(Error),
}

pub struct Router {
    x: i32,
    y: i32,
    buttons: u8,
    move_key: u32,
    move_held: bool,
    capture: Option<u32>,
    drag: Option<Drag>,
    /// What is added to a window's id to name the frame around it.
    #[cfg(any(test, wolfos_desktop))]
    frame: Option<u32>,
}

impl Router {
    pub fn new(move_key: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            buttons: 0,
            move_key,
            move_held: false,
            capture: None,
            drag: None,
            #[cfg(any(test, wolfos_desktop))]
            frame: None,
        }
    }

    /// Move a window together with the frame around it, whose id is `frame`
    /// more than its own.
    #[cfg(any(test, wolfos_desktop))]
    pub fn framed(self, frame: u32) -> Self {
        Self { frame: Some(frame), ..self }
    }

    #[cfg(any(test, wolfos_desktop))]
    pub fn pointer(&self) -> (i32, i32) {
        (self.x, self.y)
    }

    #[cfg(any(test, wolfos_desktop))]
    pub fn buttons(&self) -> u8 {
        self.buttons
    }

    #[cfg(any(test, wolfos_desktop))]
    pub fn captured(&self) -> Option<u32> {
        self.capture
    }

    #[cfg(test)]
    pub fn dragging(&self) -> Option<u32> {
        self.drag.map(|drag| drag.id)
    }

    /// Forget every button and key that is down: what saw them go down is out
    /// of reach.
    #[cfg(any(test, wolfos_desktop))]
    pub fn let_go(&mut self) {
        (self.buttons, self.move_held, self.capture, self.drag) = (0, false, None, None);
    }

    fn local<const N: usize>(&self, c: &Compositor<'_, N>, id: u32) -> Option<(i32, i32)> {
        let (x, y, _, _) = c.bounds(id).ok()?;
        Some((self.x - x, self.y - y))
    }

    /// The window pointer events go to now: the capturing one if it still
    /// exists, else the one under the pointer.
    fn target<const N: usize>(&mut self, c: &Compositor<'_, N>) -> Option<u32> {
        if let Some(id) = self.capture {
            if c.bounds(id).is_ok() {
                return Some(id);
            }
            self.capture = None;
        }
        c.hit(self.x, self.y)
    }

    fn moved<const N: usize>(
        &mut self,
        c: &mut Compositor<'_, N>,
    ) -> Result<Option<Delivery>, RouteError> {
        if let Some(drag) = self.drag {
            if c.bounds(drag.id).is_err() {
                self.drag = None;
                return Ok(None);
            }
            let clamp = |v: i32| v.clamp(-MAX_OFFSET, MAX_OFFSET);
            let (x, y) = (clamp(self.x - drag.grab_x), clamp(self.y - drag.grab_y));
            // A framed window goes with its frame, pixels and all.
            #[cfg(any(test, wolfos_desktop))]
            if let Some(frame) = self.frame.map(|frame| drag.id + frame).filter(|&frame| c.bounds(frame).is_ok())
                && let Ok((from_x, from_y, _, _)) = c.bounds(drag.id)
                && c.slide(frame, &[drag.id], (x - from_x, y - from_y)).is_ok()
            {
                return Ok(None);
            }
            c.move_to(drag.id, x, y).map_err(RouteError::Compositor)?;
            return Ok(None);
        }
        Ok(self.target(c).and_then(|id| {
            let (x, y) = self.local(c, id)?;
            Some(Delivery::Pointer {
                id,
                x,
                y,
                buttons: self.buttons,
            })
        }))
    }

    pub fn handle<const N: usize>(
        &mut self,
        c: &mut Compositor<'_, N>,
        event: Event,
    ) -> Result<Option<Delivery>, RouteError> {
        let (width, height) = c.size();
        let clamp = |x: i64, y: i64| {
            (
                x.clamp(0, i64::from(width) - 1) as i32,
                y.clamp(0, i64::from(height) - 1) as i32,
            )
        };
        match event {
            Event::PointerTo { x, y } => {
                (self.x, self.y) = clamp(x.into(), y.into());
                self.moved(c)
            }
            #[cfg(any(test, wolfos_desktop))]
            Event::PointerBy { dx, dy } => {
                (self.x, self.y) = clamp(
                    i64::from(self.x) + i64::from(dx),
                    i64::from(self.y) + i64::from(dy),
                );
                self.moved(c)
            }
            Event::Button { button, down } => {
                if button >= BUTTONS {
                    return Err(RouteError::InvalidButton);
                }
                let bit = 1u8 << button;
                if down == (self.buttons & bit != 0) {
                    // A repeated press or a release of a button that is up
                    // changes nothing.
                    return Ok(None);
                }
                if down {
                    let first = self.buttons == 0;
                    self.buttons |= bit;
                    if !first {
                        if self.drag.is_some() {
                            return Ok(None);
                        }
                        return Ok(self.target(c).and_then(|id| {
                            let (x, y) = self.local(c, id)?;
                            Some(Delivery::Button {
                                id,
                                x,
                                y,
                                button,
                                down,
                            })
                        }));
                    }
                    let Some(id) = c.press(self.x, self.y) else {
                        return Ok(None);
                    };
                    if self.move_held && bit == PRIMARY {
                        let (x, y, _, _) = c.bounds(id).map_err(RouteError::Compositor)?;
                        self.drag = Some(Drag {
                            id,
                            grab_x: self.x - x,
                            grab_y: self.y - y,
                        });
                        return Ok(None);
                    }
                    self.capture = Some(id);
                    let (x, y) = self.local(c, id).expect("pressed window exists");
                    Ok(Some(Delivery::Button {
                        id,
                        x,
                        y,
                        button,
                        down,
                    }))
                } else {
                    self.buttons &= !bit;
                    let delivery = if self.drag.is_some() {
                        None
                    } else {
                        self.target(c).and_then(|id| {
                            let (x, y) = self.local(c, id)?;
                            Some(Delivery::Button {
                                id,
                                x,
                                y,
                                button,
                                down,
                            })
                        })
                    };
                    if self.buttons == 0 {
                        self.capture = None;
                        self.drag = None;
                    }
                    Ok(delivery)
                }
            }
            #[cfg(any(test, wolfos_desktop))]
            Event::Wheel { dy } => {
                if self.drag.is_some() || dy == 0 {
                    return Ok(None);
                }
                Ok(self.target(c).and_then(|id| {
                    let (x, y) = self.local(c, id)?;
                    Some(Delivery::Wheel { id, x, y, dy })
                }))
            }
            Event::Key { code, down } => {
                if code == self.move_key {
                    self.move_held = down;
                    return Ok(None);
                }
                Ok(c.focused().map(|id| Delivery::Key { id, code, down }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 100;
    const H: u32 = 80;
    const SUPER: u32 = 0xe3;
    const OPAQUE: u32 = 0xff11_2233;

    fn desktop<'a>(a: &'a [u32], b: &'a [u32]) -> Compositor<'a, 4> {
        let mut c = Compositor::<4>::new(W, H, 0xff00_0000).unwrap();
        c.add(1, 10, 10, 30, 20, a, true).unwrap();
        c.add(2, 30, 20, 30, 20, b, true).unwrap();
        c
    }

    fn pixels() -> Vec<u32> {
        vec![OPAQUE; 30 * 20]
    }

    #[test]
    fn hover_goes_to_the_window_under_the_pointer_in_local_coordinates() {
        let (a, b) = (pixels(), pixels());
        let mut c = desktop(&a, &b);
        let mut r = Router::new(SUPER);
        let to = |x, y| Event::PointerTo { x, y };
        assert_eq!(
            r.handle(&mut c, to(12, 13)).unwrap(),
            Some(Delivery::Pointer {
                id: 1,
                x: 2,
                y: 3,
                buttons: 0
            })
        );
        assert_eq!(
            r.handle(&mut c, to(35, 25)).unwrap(),
            Some(Delivery::Pointer {
                id: 2,
                x: 5,
                y: 5,
                buttons: 0
            })
        );
        assert_eq!(r.handle(&mut c, to(90, 70)).unwrap(), None);
        // Clamped to the screen, including extreme values.
        assert_eq!(r.handle(&mut c, to(i32::MAX, i32::MIN)).unwrap(), None);
        assert_eq!(r.pointer(), (99, 0));
        r.handle(
            &mut c,
            Event::PointerBy {
                dx: i32::MIN,
                dy: i32::MAX,
            },
        )
        .unwrap();
        assert_eq!(r.pointer(), (0, 79));
        assert_eq!(
            r.handle(&mut c, Event::PointerBy { dx: 11, dy: -68 })
                .unwrap(),
            Some(Delivery::Pointer {
                id: 1,
                x: 1,
                y: 1,
                buttons: 0
            })
        );
    }

    #[test]
    fn a_press_focuses_raises_and_captures_until_all_buttons_are_up() {
        let (a, b) = (pixels(), pixels());
        let mut c = desktop(&a, &b);
        let mut r = Router::new(SUPER);
        r.handle(&mut c, Event::PointerTo { x: 15, y: 15 }).unwrap();
        assert_eq!(
            r.handle(
                &mut c,
                Event::Button {
                    button: 0,
                    down: true
                }
            )
            .unwrap(),
            Some(Delivery::Button {
                id: 1,
                x: 5,
                y: 5,
                button: 0,
                down: true
            })
        );
        assert_eq!(
            (c.focused(), c.order().last(), r.captured()),
            (Some(1), Some(1), Some(1))
        );
        // Outside the window and over window 2, still window 1.
        assert_eq!(
            r.handle(&mut c, Event::PointerTo { x: 80, y: 60 }).unwrap(),
            Some(Delivery::Pointer {
                id: 1,
                x: 70,
                y: 50,
                buttons: 1
            })
        );
        // A second button joins the capture; a repeat changes nothing.
        assert_eq!(
            r.handle(
                &mut c,
                Event::Button {
                    button: 2,
                    down: true
                }
            )
            .unwrap(),
            Some(Delivery::Button {
                id: 1,
                x: 70,
                y: 50,
                button: 2,
                down: true
            })
        );
        assert_eq!(
            r.handle(
                &mut c,
                Event::Button {
                    button: 2,
                    down: true
                }
            )
            .unwrap(),
            None
        );
        assert_eq!(
            r.handle(
                &mut c,
                Event::Button {
                    button: 0,
                    down: false
                }
            )
            .unwrap(),
            Some(Delivery::Button {
                id: 1,
                x: 70,
                y: 50,
                button: 0,
                down: false
            })
        );
        assert_eq!(r.captured(), Some(1));
        r.handle(
            &mut c,
            Event::Button {
                button: 2,
                down: false,
            },
        )
        .unwrap();
        assert_eq!((r.captured(), r.buttons()), (None, 0));
        // A release of a button that is up is ignored.
        assert_eq!(
            r.handle(
                &mut c,
                Event::Button {
                    button: 2,
                    down: false
                }
            )
            .unwrap(),
            None
        );
        assert_eq!(
            r.handle(
                &mut c,
                Event::Button {
                    button: 8,
                    down: true
                }
            ),
            Err(RouteError::InvalidButton)
        );
        // A press on the background clears focus and captures nothing.
        assert_eq!(
            r.handle(
                &mut c,
                Event::Button {
                    button: 0,
                    down: true
                }
            )
            .unwrap(),
            None
        );
        assert_eq!((c.focused(), r.captured()), (None, None));
        assert_eq!(
            r.handle(&mut c, Event::PointerTo { x: 15, y: 15 }).unwrap(),
            Some(Delivery::Pointer {
                id: 1,
                x: 5,
                y: 5,
                buttons: 1
            })
        );
    }

    #[test]
    fn keys_and_wheel_follow_focus_and_pointer() {
        let (a, b) = (pixels(), pixels());
        let mut c = desktop(&a, &b);
        let mut r = Router::new(SUPER);
        assert_eq!(c.focused(), Some(2));
        assert_eq!(
            r.handle(
                &mut c,
                Event::Key {
                    code: 4,
                    down: true
                }
            )
            .unwrap(),
            Some(Delivery::Key {
                id: 2,
                code: 4,
                down: true
            })
        );
        r.handle(&mut c, Event::PointerTo { x: 12, y: 12 }).unwrap();
        assert_eq!(
            r.handle(&mut c, Event::Wheel { dy: -3 }).unwrap(),
            Some(Delivery::Wheel {
                id: 1,
                x: 2,
                y: 2,
                dy: -3
            })
        );
        assert_eq!(r.handle(&mut c, Event::Wheel { dy: 0 }).unwrap(), None);
        // The wheel doesn't move focus; a click does.
        assert_eq!(
            r.handle(
                &mut c,
                Event::Key {
                    code: 5,
                    down: true
                }
            )
            .unwrap(),
            Some(Delivery::Key {
                id: 2,
                code: 5,
                down: true
            })
        );
        r.handle(
            &mut c,
            Event::Button {
                button: 0,
                down: true,
            },
        )
        .unwrap();
        r.handle(
            &mut c,
            Event::Button {
                button: 0,
                down: false,
            },
        )
        .unwrap();
        assert_eq!(
            r.handle(
                &mut c,
                Event::Key {
                    code: 5,
                    down: false
                }
            )
            .unwrap(),
            Some(Delivery::Key {
                id: 1,
                code: 5,
                down: false
            })
        );
        // The move key is never delivered.
        assert_eq!(
            r.handle(
                &mut c,
                Event::Key {
                    code: SUPER,
                    down: true
                }
            )
            .unwrap(),
            None
        );
        assert_eq!(
            r.handle(
                &mut c,
                Event::Key {
                    code: SUPER,
                    down: false
                }
            )
            .unwrap(),
            None
        );
        c.remove(1).unwrap();
        c.remove(2).unwrap();
        assert_eq!(
            r.handle(
                &mut c,
                Event::Key {
                    code: 4,
                    down: true
                }
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn a_framed_window_is_dragged_with_its_frame_and_its_pixels() {
        let (a, b) = (pixels(), pixels());
        let inner = vec![OPAQUE; 10 * 10];
        let mut c = desktop(&a, &b);
        c.add(9, 32, 24, 10, 10, &inner, true).unwrap();
        c.take_changes();
        let mut r = Router::new(SUPER).framed(7);
        // Window 2 is no frame of window 9 to a router that isn't told so.
        for event in [
            Event::PointerTo { x: 35, y: 28 }, Event::Key { code: SUPER, down: true }, Event::Button { button: 0, down: true },
        ] {
            r.handle(&mut c, event).unwrap();
        }
        assert_eq!(r.dragging(), Some(9));
        c.add(16, 30, 22, 30, 18, &a[..30 * 18], true).unwrap();
        c.raise(9).unwrap();
        c.take_changes();
        r.handle(&mut c, Event::PointerBy { dx: 4, dy: -3 }).unwrap();
        assert_eq!((c.bounds(9).unwrap(), c.bounds(16).unwrap()), ((36, 21, 10, 10), (34, 19, 30, 18)));
        let slide = c.take_changes().slide.unwrap();
        assert_eq!((slide.by, slide.from.width, slide.from.height), ((4, -3), 30, 18));
        // Without its frame it moves alone.
        r.handle(&mut c, Event::PointerBy { dx: 1, dy: 0 }).unwrap();
        c.remove(16).unwrap();
        c.take_changes();
        r.handle(&mut c, Event::PointerBy { dx: 1, dy: 0 }).unwrap();
        assert_eq!(c.bounds(9).unwrap(), (38, 21, 10, 10));
        assert_eq!(c.take_changes().slide, None);
    }

    #[test]
    fn the_move_key_turns_a_primary_press_into_a_drag() {
        let (a, b) = (pixels(), pixels());
        let mut c = desktop(&a, &b);
        let mut r = Router::new(SUPER);
        r.handle(
            &mut c,
            Event::Key {
                code: SUPER,
                down: true,
            },
        )
        .unwrap();
        r.handle(&mut c, Event::PointerTo { x: 14, y: 12 }).unwrap();
        assert_eq!(
            r.handle(
                &mut c,
                Event::Button {
                    button: 0,
                    down: true
                }
            )
            .unwrap(),
            None
        );
        assert_eq!((r.dragging(), c.focused()), (Some(1), Some(1)));
        assert_eq!(
            r.handle(&mut c, Event::PointerBy { dx: 20, dy: 30 })
                .unwrap(),
            None
        );
        assert_eq!(c.bounds(1).unwrap(), (30, 40, 30, 20));
        // Other buttons and the wheel are swallowed during the drag.
        assert_eq!(
            r.handle(
                &mut c,
                Event::Button {
                    button: 1,
                    down: true
                }
            )
            .unwrap(),
            None
        );
        assert_eq!(r.handle(&mut c, Event::Wheel { dy: 1 }).unwrap(), None);
        assert_eq!(
            r.handle(
                &mut c,
                Event::Button {
                    button: 1,
                    down: false
                }
            )
            .unwrap(),
            None
        );
        // Dragging the pointer to the corner moves the window as far as the
        // pointer can go.
        r.handle(&mut c, Event::PointerTo { x: -500, y: -500 })
            .unwrap();
        assert_eq!(c.bounds(1).unwrap(), (-4, -2, 30, 20));
        assert_eq!(
            r.handle(
                &mut c,
                Event::Button {
                    button: 0,
                    down: false
                }
            )
            .unwrap(),
            None
        );
        assert_eq!(r.dragging(), None);
        // With the move key up again, a press is an ordinary click.
        r.handle(
            &mut c,
            Event::Key {
                code: SUPER,
                down: false,
            },
        )
        .unwrap();
        assert!(matches!(
            r.handle(
                &mut c,
                Event::Button {
                    button: 0,
                    down: true
                }
            )
            .unwrap(),
            Some(Delivery::Button { id: 1, .. })
        ));
        r.handle(
            &mut c,
            Event::Button {
                button: 0,
                down: false,
            },
        )
        .unwrap();
        // A secondary press with the move key is a click too.
        r.handle(
            &mut c,
            Event::Key {
                code: SUPER,
                down: true,
            },
        )
        .unwrap();
        assert!(matches!(
            r.handle(
                &mut c,
                Event::Button {
                    button: 1,
                    down: true
                }
            )
            .unwrap(),
            Some(Delivery::Button {
                id: 1,
                button: 1,
                ..
            })
        ));
        assert_eq!(r.dragging(), None);
    }

    #[test]
    fn a_window_that_goes_away_drops_its_capture_and_drag() {
        let (a, b) = (pixels(), pixels());
        let mut c = desktop(&a, &b);
        let mut r = Router::new(SUPER);
        r.handle(&mut c, Event::PointerTo { x: 50, y: 30 }).unwrap();
        r.handle(
            &mut c,
            Event::Button {
                button: 0,
                down: true,
            },
        )
        .unwrap();
        assert_eq!(r.captured(), Some(2));
        c.remove(2).unwrap();
        assert_eq!(
            r.handle(&mut c, Event::PointerTo { x: 15, y: 15 }).unwrap(),
            Some(Delivery::Pointer {
                id: 1,
                x: 5,
                y: 5,
                buttons: 1
            })
        );
        assert_eq!(r.captured(), None);
        r.handle(
            &mut c,
            Event::Button {
                button: 0,
                down: false,
            },
        )
        .unwrap();

        r.handle(
            &mut c,
            Event::Key {
                code: SUPER,
                down: true,
            },
        )
        .unwrap();
        r.handle(
            &mut c,
            Event::Button {
                button: 0,
                down: true,
            },
        )
        .unwrap();
        assert_eq!(r.dragging(), Some(1));
        c.remove(1).unwrap();
        assert_eq!(
            r.handle(&mut c, Event::PointerBy { dx: 3, dy: 3 }).unwrap(),
            None
        );
        assert_eq!(r.dragging(), None);
        r.handle(
            &mut c,
            Event::Button {
                button: 0,
                down: false,
            },
        )
        .unwrap();
        assert_eq!(r.buttons(), 0);
    }

    #[test]
    fn random_event_streams_keep_the_router_consistent() {
        let (a, b, d) = (pixels(), pixels(), vec![0u32; 10 * 10]);
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..200 {
            let mut c = desktop(&a, &b);
            // A fully transparent window never takes the pointer.
            c.add(3, 0, 0, 10, 10, &d, false).unwrap();
            let mut r = Router::new(SUPER);
            for _ in 0..200 {
                let n = next();
                let event = match n % 6 {
                    0 => Event::PointerTo {
                        x: (n >> 8) as i32 % 140 - 20,
                        y: (n >> 24) as i32 % 120 - 20,
                    },
                    1 => Event::PointerBy {
                        dx: (n >> 8) as i8 as i32,
                        dy: (n >> 16) as i8 as i32,
                    },
                    2 | 3 => Event::Button {
                        button: (n >> 8) as u8 % 3,
                        down: n & 0x100_0000 != 0,
                    },
                    4 => Event::Wheel {
                        dy: (n >> 8) as i8 as i32,
                    },
                    _ => Event::Key {
                        code: if n & 0x100 != 0 { SUPER } else { 7 },
                        down: n & 0x200 != 0,
                    },
                };
                let delivery = r.handle(&mut c, event).unwrap();
                let (x, y) = r.pointer();
                assert!((0..W as i32).contains(&x) && (0..H as i32).contains(&y));
                assert_ne!(c.hit(x, y), Some(3));
                if r.buttons() == 0 {
                    assert_eq!((r.captured(), r.dragging()), (None, None));
                }
                assert!(r.captured().is_none() || r.dragging().is_none());
                match delivery {
                    Some(Delivery::Pointer {
                        id, x: lx, y: ly, ..
                    })
                    | Some(Delivery::Button {
                        id, x: lx, y: ly, ..
                    })
                    | Some(Delivery::Wheel {
                        id, x: lx, y: ly, ..
                    }) => {
                        assert_ne!(id, 3);
                        assert!(r.dragging().is_none());
                        let (wx, wy, ww, wh) = c.bounds(id).unwrap();
                        assert_eq!((lx + wx, ly + wy), (x, y));
                        let inside = (0..ww as i32).contains(&lx) && (0..wh as i32).contains(&ly);
                        assert!(
                            inside
                                || r.captured() == Some(id)
                                || matches!(delivery, Some(Delivery::Button { down: false, .. }))
                        );
                    }
                    Some(Delivery::Key { id, code, .. }) => {
                        assert_eq!((Some(id), code), (c.focused(), 7));
                    }
                    None => {}
                }
            }
        }
    }
}
