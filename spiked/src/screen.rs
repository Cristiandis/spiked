//! The native screens drawn over the game: server list and "open elsewhere" QR code.
//! Drawn on the CPU into a buffer that `overlay` composites at swap time.
use crate::{overlay, route::Page, servers::{self, Filter, Job, Join, Source}};
use nxrs::alloc::{boxed::Box, format, string::String, vec, vec::Vec};
use nxrs::pad::{Buttons, Pad};
use nxrs::pl::{Pl, SharedFontType};
use nxrs_gui::theme::DARK;
use nxrs_gui::{Canvas, Event, Item, Key, Rect, Style, Tab, Text, Ui};
use qrcodegen_no_heap::{QrCode, QrCodeEcc, Version};

const WIDTH: usize = 1280;
const HEIGHT: usize = 720;
const REFRESH: u32 = 1;
const CLOSE: u32 = 2;
const MORE: u32 = 3;
const SOURCE: u32 = 4;
const ORDER: u32 = 5;
const FULL: u32 = 6;
const FIRST_SERVER: u32 = 100;

pub enum Outcome {
    Stay,
    Close,
    /// Launch JSON for the chosen server.
    Join(String),
}

struct ServerList {
    /// 0 until looked up from `universe`.
    place: i64,
    universe: i64,
    ui: Ui,
    filter: Filter,
    servers: Vec<servers::Server>,
    next: Option<String>,
    loading: bool,
    /// Replies to older requests are ignored.
    generation: u32,
    error: Option<String>,
}

enum View {
    Servers(ServerList),
    Link(String),
}

impl ServerList {
    fn new(place: i64, universe: i64, generation: u32) -> Self {
        let tab = Tab { title: "Servers".into(), separated: false, items: Vec::new() };
        Self {
            place,
            universe,
            ui: Ui::new("Servers", vec![tab]),
            filter: Filter { source: Source::Public, ascending: false, hide_full: true },
            servers: Vec::new(),
            next: None,
            loading: false,
            generation,
            error: None,
        }
    }

    fn rebuild(&mut self) {
        let button = |id, text: &str| Item::Button { id, text: text.into(), style: Style::Default };
        let source = match self.filter.source {
            Source::Public => "Showing: public servers",
            Source::Friends => "Showing: friends here",
            Source::Private => "Showing: private servers",
        };
        let mut items = vec![button(SOURCE, source)];
        if self.filter.source != Source::Friends {
            let order = if self.filter.ascending { "Order: fewest players" } else { "Order: most players" };
            items.push(button(ORDER, order));
            items.push(Item::Bool { id: FULL, title: "Hide full servers".into(), on: self.filter.hide_full });
        }
        items.push(button(REFRESH, "Refresh"));
        items.push(button(CLOSE, "Close"));
        if let Some(error) = &self.error {
            items.push(Item::Label(error.clone()));
        } else if self.servers.is_empty() && !self.loading {
            items.push(Item::Label("Nothing to show.".into()));
        }
        for (i, server) in self.servers.iter().enumerate() {
            items.push(Item::Detail {
                id: FIRST_SERVER + i as u32,
                title: server.title.clone(),
                detail: server.detail.clone(),
            });
        }
        if self.loading {
            items.push(Item::Spinner);
        } else if self.next.is_some() {
            items.push(button(MORE, "Load more"));
        } else if !self.servers.is_empty() {
            // Keeps the row count from shrinking under the highlight.
            items.push(Item::Detail { id: 0, title: "End of list".into(), detail: String::new() });
        }
        self.ui.tabs[0].items = items;
    }

    fn load(&mut self, cursor: Option<String>) {
        self.loading = true;
        self.error = None;
        let job = Job {
            generation: self.generation,
            place: self.place,
            universe: self.universe,
            filter: self.filter,
            cursor,
        };
        if !servers::request(job) {
            self.loading = false;
            self.error = Some("Could not start the network thread".into());
        }
        self.rebuild();
    }

    fn reload(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.servers.clear();
        self.next = None;
        self.load(None);
    }

    /// Takes a finished request, and asks for the next page near the bottom.
    fn poll(&mut self) -> bool {
        if let Some(reply) = servers::poll()
            && reply.generation == self.generation
        {
            self.loading = false;
            self.place = reply.place;
            match reply.result {
                Ok(mut listing) => {
                    self.servers.append(&mut listing.servers);
                    self.next = listing.next;
                }
                Err(error) => {
                    crate::log::line(&format!("servers: {error}"));
                    self.error = Some(error);
                    self.next = None;
                }
            }
            self.rebuild();
            return true;
        }
        // Lazy loading: a row among the last four is near the bottom of the view.
        let near_end = self
            .ui
            .item_index_at(800, 600)
            .is_some_and(|row| row + 4 >= self.ui.tabs[0].items.len());
        if near_end && !self.loading && self.next.is_some() {
            let cursor = self.next.take();
            self.load(cursor);
            return true;
        }
        false
    }

    fn handle(&mut self, event: Event) -> Outcome {
        let id = match event {
            Event::Toggle(FULL, on) => {
                self.filter.hide_full = on;
                self.reload();
                return Outcome::Stay;
            }
            Event::Click(id) => id,
            _ => return Outcome::Stay,
        };
        match id {
            CLOSE => return Outcome::Close,
            REFRESH => self.reload(),
            SOURCE => {
                self.filter.source = match self.filter.source {
                    Source::Public => Source::Friends,
                    Source::Friends => Source::Private,
                    Source::Private => Source::Public,
                };
                self.reload();
            }
            ORDER => {
                self.filter.ascending = !self.filter.ascending;
                self.reload();
            }
            MORE => {
                if let Some(cursor) = self.next.take() {
                    self.load(Some(cursor));
                }
            }
            _ => {
                if let Some(join) = id.checked_sub(FIRST_SERVER).and_then(|i| self.servers.get(i as usize)).and_then(|s| s.join.as_ref()) {
                    let target = match join {
                        Join::Instance(id) => format!("\"gameInstanceId\":\"{id}\""),
                        Join::AccessCode(code) => format!("\"accessCode\":\"{code}\""),
                        Join::Follow(user) => format!("\"userId\":{user}"),
                    };
                    return Outcome::Join(format!("{{\"placeId\":{},{target}}}", self.place));
                }
            }
        }
        Outcome::Stay
    }
}

pub struct Screen {
    text: Text<'static>,
    pixels: Vec<u8>,
    view: Option<View>,
    tick: u32,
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
            pixels: vec![0; WIDTH * HEIGHT * 4],
            view: None,
            tick: 0,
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
            list.ui.input(Key::A);
            View::Servers(list)
        };
        self.view = Some(match page {
            Page::Servers { place } => servers(place, 0),
            Page::ExperienceServers { universe } => servers(0, universe),
            Page::Link { url } => View::Link(url),
        });
        self.tick = 0;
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
        let mut canvas = Canvas::new(&mut self.pixels, WIDTH * 4, &mut self.text);
        match view {
            View::Servers(list) => list.ui.draw(&mut canvas, &DARK, self.tick),
            View::Link(url) => draw_link(&mut canvas, url),
        }
        overlay::publish(&self.pixels);
    }

    pub fn update(&mut self, pad: &Pad, touch: Option<(i32, i32)>) -> Outcome {
        let loaded = match &mut self.view {
            Some(View::Servers(list)) => list.poll(),
            _ => false,
        };
        self.tick = self.tick.wrapping_add(1);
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
        let outcome = match &mut self.view {
            None => Outcome::Close,
            Some(_) if down.intersects(Buttons::B) => Outcome::Close,
            Some(View::Link(_)) => match tap {
                Some((x, y)) if close_button().contains(x, y) => Outcome::Close,
                _ => Outcome::Stay,
            },
            Some(View::Servers(list)) => {
                list.ui.scroll_by(scroll);
                let keys = [
                    (Buttons::UP.union(Buttons::STICK_L_UP), Key::Up),
                    (Buttons::DOWN.union(Buttons::STICK_L_DOWN), Key::Down),
                    (Buttons::A, Key::A),
                ];
                let mut event = tap.and_then(|(x, y)| list.ui.touch(x, y));
                for (mask, key) in keys {
                    if down.intersects(mask) {
                        event = list.ui.input(key).or(event);
                    }
                }
                event.map_or(Outcome::Stay, |event| list.handle(event))
            }
        };
        if matches!(outcome, Outcome::Stay) && (loaded || !down.is_empty() || scroll != 0 || tap.is_some() || self.tick % 4 == 0) {
            self.draw();
        }
        outcome
    }
}

fn close_button() -> Rect {
    Rect::new(540, 630, 200, 60)
}

fn centered(canvas: &mut Canvas, text: &str, y: i32, size: u32, color: u32) {
    let x = (WIDTH as i32 - canvas.text.width(text, size)) / 2;
    canvas.text(text, x, y, size, color);
}

fn draw_link(canvas: &mut Canvas, url: &str) {
    canvas.rect(Rect::new(0, 0, WIDTH as i32, HEIGHT as i32), DARK.background);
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
