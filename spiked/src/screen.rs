//! The native screens drawn over the game: server list and "open elsewhere" QR code.
//! Drawn on the CPU into a buffer that `overlay` composites at swap time.
use crate::{overlay, route::Page, server_page::ServerList, servers::Join};
use nxrs::alloc::{boxed::Box, format, string::String};
use nxrs::pad::{Buttons, Pad};
use nxrs::pl::{Pl, SharedFontType};
use nxrs_gui::theme::DARK;
use nxrs_gui::{DrawTarget, Mesh, Rect, Text};
use qrcodegen_no_heap::{QrCode, QrCodeEcc, Version};

const WIDTH: usize = 1280;
pub enum Outcome {
    Stay,
    Close,
    /// Launch JSON for the chosen server.
    Join(String),
}

enum View {
    Servers(ServerList),
    Link(String),
}

pub struct Screen {
    text: Text<'static>,
    mesh: Mesh,
    view: Option<View>,
    /// Keeps request numbers unique across openings.
    opened: u32,
    touch_start: Option<(i32, i32)>,
    touch_last: (i32, i32),
    dragged: bool,
    wait_release: bool,
}

impl Screen {
    pub fn new() -> Option<Self> {
        // The font mapping lives as long as the service, so both stay for the process.
        let pl: &'static Pl = Box::leak(Box::new(Pl::open().ok()??));
        let font = Box::leak(Box::new(pl.shared_font(SharedFontType::Standard).ok()?));
        Some(Self {
            text: Text::new(font.data())?,
            mesh: Mesh::default(),
            view: None,
            opened: 0,
            touch_start: None,
            touch_last: (0, 0),
            dragged: false,
            wait_release: false,
        })
    }

    pub fn is_open(&self) -> bool {
        self.view.is_some()
    }

    pub fn open(&mut self, page: Page) {
        self.opened = self.opened.wrapping_add(1);
        let generation = self.opened << 16;
        let servers = |place, universe| {
            let mut list = ServerList::new(place, universe, generation);
            list.load(None);
            View::Servers(list)
        };
        self.view = Some(match page {
            Page::Servers { place } => servers(place, 0),
            Page::ExperienceServers { universe } => servers(0, universe),
            Page::Link { url } => View::Link(url),
        });
        self.touch_start = None;
        self.wait_release = true;
        self.draw();
    }

    pub fn close(&mut self) {
        self.view = None;
        overlay::hide();
    }

    fn draw(&mut self) {
        let Some(view) = &mut self.view else { return; };
        self.mesh.build(&mut self.text, |canvas| match view {
            View::Servers(list) => list.draw(canvas),
            View::Link(url) => draw_link(canvas, url),
        });
        overlay::publish(&self.mesh);
    }

    pub fn update(&mut self, pad: &Pad, touch: Option<(i32, i32)>) -> Outcome {
        let loaded = match &mut self.view {
            Some(View::Servers(list)) => list.poll(),
            _ => false,
        };
        let down = pad.buttons_down();
        // A touch that was held when the screen opened does not count.
        self.wait_release &= touch.is_some();
        let mut tap = None;
        let mut scroll = 0;
        if !self.wait_release {
            match (self.touch_start, touch) {
                (None, Some(point)) => {
                    self.touch_start = Some(point);
                    self.touch_last = point;
                    self.dragged = false;
                }
                (Some(start), Some(point)) => {
                    self.dragged |= (point.0 - start.0).abs() > 10 || (point.1 - start.1).abs() > 10;
                    if self.dragged {
                        scroll = self.touch_last.1 - point.1;
                    }
                    self.touch_last = point;
                }
                (Some(start), None) => {
                    self.touch_start = None;
                    if !self.dragged {
                        tap = Some(start);
                    }
                }
                (None, None) => {}
            }
        }
        let back = down.intersects(Buttons::B);
        let outcome = match &mut self.view {
            None => Outcome::Close,
            Some(View::Servers(list)) if back => {
                if list.back() {
                    Outcome::Stay
                } else {
                    Outcome::Close
                }
            }
            Some(_) if back => Outcome::Close,
            Some(View::Link(_)) => match tap {
                Some((x, y)) if close_button().contains(x, y) => Outcome::Close,
                _ => Outcome::Stay,
            },
            Some(View::Servers(list)) => {
                list.scroll_by(scroll);
                let mut join = list.button(down);
                if let Some((x, y)) = tap {
                    join = list.tap(x, y).or(join);
                }
                match join {
                    Some(join) => {
                        let target = match join {
                            Join::Instance(id) => format!("\"gameInstanceId\":\"{id}\""),
                            Join::AccessCode(code) => format!("\"accessCode\":\"{code}\""),
                            Join::Follow(user) => format!("\"userId\":{user}"),
                        };
                        Outcome::Join(format!("{{\"placeId\":{},{target}}}", list.place))
                    }
                    None => Outcome::Stay,
                }
            }
        };
        if matches!(outcome, Outcome::Stay) && (loaded || !down.is_empty() || scroll != 0 || tap.is_some()) {
            self.draw();
        }
        outcome
    }
}

fn close_button() -> Rect {
    Rect::new(540, 630, 200, 60)
}

fn centered(canvas: &mut impl DrawTarget, text: &str, y: i32, size: u32, color: u32) {
    let x = (WIDTH as i32 - canvas.text_width(text, size)) / 2;
    canvas.text(text, x, y, size, color);
}

fn draw_link(canvas: &mut impl DrawTarget, url: &str) {
    canvas.rect(Rect::new(0, 0, WIDTH as i32, 720), DARK.background);
    // Signed out, this is most likely the password login's web page, which
    // cannot sign this console in from another device.
    if !jni::logged_in() {
        centered(canvas, "To sign in, press B and choose Quick Sign-In", 50, 30, DARK.text);
        centered(canvas, "Password sign-in doesn't work here, and this page won't sign in this console.", 92, 20, DARK.text);
        canvas.round_rect(close_button(), 5, DARK.button_bg, 255);
        centered(canvas, "B  Close", 660, 22, DARK.text);
        return;
    }
    centered(canvas, "Open this page on another device", 50, 30, DARK.text);
    centered(canvas, "You may need to sign in to Roblox there.", 92, 20, DARK.text);
    // Version 20 holds 666 bytes at this error correction level.
    const MAX: Version = Version::new(20);
    let mut temp = [0u8; MAX.buffer_len()];
    let mut out = [0u8; MAX.buffer_len()];
    match QrCode::encode_text(url, &mut temp, &mut out, QrCodeEcc::Medium, Version::MIN, MAX, None, true) {
        Ok(code) => {
            let modules = code.size();
            // Four light modules of quiet zone on each side.
            let scale = 460 / (modules + 8);
            let side = scale * (modules + 8);
            let (left, top) = ((WIDTH as i32 - side) / 2, 120);
            canvas.rect(Rect::new(left, top, side, side), 0xFFFFFF);
            for y in 0..modules {
                for x in 0..modules {
                    if code.get_module(x, y) {
                        canvas.rect(Rect::new(left + (x + 4) * scale, top + (y + 4) * scale, scale, scale), 0);
                    }
                }
            }
        }
        Err(_) => centered(canvas, "This link is too long for a QR code.", 340, 24, DARK.text),
    }
    let mut shown: String = url.chars().take(90).collect();
    if shown.len() < url.len() {
        shown.push('…');
    }
    centered(canvas, &shown, 602, 18, DARK.text);
    canvas.round_rect(close_button(), 5, DARK.button_bg, 255);
    centered(canvas, "B  Close", 660, 22, DARK.text);
}
