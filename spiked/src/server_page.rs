//! The server list, laid out like the one on roblox.com.
use crate::servers::{self, Filter, Job, Join, Sort, Source};
use nxrs::alloc::{format, string::String, vec::Vec, collections::BTreeMap};
use nxrs::pad::Buttons;
use nxrs_gui::{DrawTarget, Image, Rect};

const BG: u32 = 0x1B1B1D;
const CARD: u32 = 0x2C2D31;
const BUTTON: u32 = 0x3A3B40;
const BLUE: u32 = 0x335FFF;
const WHITE: u32 = 0xF7F7F8;
const GREY: u32 = 0xA5A7AD;
const TOP: i32 = 144;
const ROW: i32 = 266;
/// Controls in the bar: three tabs, sort, exclude full, refresh.
const BAR: [Rect; 6] = [
    Rect::new(40, 82, 130, 44),
    Rect::new(180, 82, 130, 44),
    Rect::new(320, 82, 130, 44),
    Rect::new(580, 82, 340, 44),
    Rect::new(944, 82, 160, 44),
    Rect::new(1120, 82, 120, 44),
];
const SORTS: [(Sort, &str); 4] = [
    (Sort::Recommended, "Recommended For You"),
    (Sort::Ping, "Best Connection (Ping)"),
    (Sort::Most, "Most Players"),
    (Sort::Fewest, "Fewest Players"),
];

fn option_rect(i: usize) -> Rect {
    Rect::new(580, 130 + i as i32 * 48, 340, 48)
}

pub struct ServerList {
    /// 0 until looked up from `universe`.
    pub place: i64,
    universe: i64,
    filter: Filter,
    servers: Vec<servers::Server>,
    next: Option<String>,
    loading: bool,
    /// Replies to older requests are ignored.
    generation: u32,
    error: Option<String>,
    /// 0..6 is the bar, then the cards, then "Load More".
    focus: usize,
    /// Highlighted sort option while the dropdown is open.
    menu: Option<usize>,
    scroll: i32,
    /// By player token.
    avatars: BTreeMap<String, Image>,
    /// Tokens of the cards on screen at the last request.
    wanted: Vec<String>,
    /// Pictures arrived but not drawn yet, and frames since the last such draw.
    fresh: bool,
    waited: u8,
}

impl ServerList {
    pub fn new(place: i64, universe: i64, generation: u32) -> Self {
        let filter = Filter { source: Source::Public, sort: Sort::Recommended, hide_full: true };
        Self { place, universe, filter, servers: Vec::new(), next: None, loading: false, generation, error: None, focus: 0, menu: None, scroll: 0, avatars: BTreeMap::new(), wanted: Vec::new(), fresh: false, waited: 0 }
    }

    pub fn load(&mut self, cursor: Option<String>) {
        self.loading = true;
        self.error = None;
        let job = Job { generation: self.generation, place: self.place, universe: self.universe, filter: self.filter, cursor };
        if !servers::request(job) {
            self.loading = false;
            self.error = Some("Could not start the network thread".into());
        }
    }

    fn reload(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.servers.clear();
        self.next = None;
        self.scroll = 0;
        self.focus = self.focus.min(BAR.len() - 1);
        self.load(None);
    }

    /// Loads pictures only for the cards on screen.
    fn want_visible(&mut self) {
        let visible: Vec<&String> = self
            .servers
            .iter()
            .enumerate()
            .filter(|&(i, _)| {
                let card = self.card(i);
                card.y + card.h > TOP && card.y < 720
            })
            .flat_map(|(_, server)| &server.tokens)
            .collect();
        if visible.iter().copied().eq(&self.wanted) {
            return;
        }
        let missing: Vec<String> = visible.iter().filter(|&&t| !self.avatars.contains_key(t)).map(|&t| t.clone()).collect();
        self.wanted = visible.into_iter().cloned().collect();
        if !missing.is_empty() {
            servers::want(missing);
        }
    }

    /// Takes a finished request. True when the page changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some((token, image)) = servers::poll_avatar() {
            self.avatars.insert(token, image);
            self.fresh = true;
        }
        self.want_visible();
        // Several pictures per redraw: each one re-uploads the whole atlas.
        self.waited = self.waited.saturating_add(1);
        if self.fresh && self.waited >= 15 {
            (self.fresh, self.waited, changed) = (false, 0, true);
        }
        let Some(reply) = servers::poll().filter(|r| r.generation == self.generation) else { return changed; };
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
        self.focus = self.focus.min(self.last());
        true
    }

    /// Index of the last thing that can be focused.
    fn last(&self) -> usize {
        BAR.len() - 1 + self.servers.len() + usize::from(self.next.is_some())
    }

    fn card(&self, i: usize) -> Rect {
        Rect::new(40 + (i % 4) as i32 * 304, TOP + 6 + (i / 4) as i32 * ROW - self.scroll, 288, 250)
    }

    fn more(&self) -> Rect {
        let rows = self.servers.len().div_ceil(4) as i32;
        Rect::new(540, TOP + 6 + rows * ROW - self.scroll, 200, 44)
    }

    fn max_scroll(&self) -> i32 {
        let bottom = self.more().y + self.scroll + 60;
        (bottom - 720).max(0)
    }

    pub fn scroll_by(&mut self, delta: i32) {
        self.scroll = (self.scroll + delta).clamp(0, self.max_scroll());
    }

    fn reveal(&mut self) {
        let Some(i) = self.focus.checked_sub(BAR.len()) else { return; };
        let rect = if i < self.servers.len() { self.card(i) } else { self.more() };
        if rect.y < TOP + 6 {
            self.scroll_by(rect.y - TOP - 6);
        } else if rect.y + rect.h > 710 {
            self.scroll_by(rect.y + rect.h - 710);
        }
    }

    /// Returns the server to join, if one was chosen.
    pub fn button(&mut self, down: Buttons) -> Option<Join> {
        let up = down.intersects(Buttons::UP.union(Buttons::STICK_L_UP));
        let dn = down.intersects(Buttons::DOWN.union(Buttons::STICK_L_DOWN));
        if let Some(at) = self.menu {
            if up { self.menu = Some(at.saturating_sub(1)); }
            if dn { self.menu = Some((at + 1).min(SORTS.len() - 1)); }
            if down.intersects(Buttons::A) { self.pick(at); }
            return None;
        }
        let (at, bar, last) = (self.focus, BAR.len(), self.last());
        if down.intersects(Buttons::LEFT.union(Buttons::STICK_L_LEFT)) {
            self.focus = at.saturating_sub(1);
        }
        if down.intersects(Buttons::RIGHT.union(Buttons::STICK_L_RIGHT)) {
            self.focus = (at + 1).min(last);
        }
        if up && at >= bar {
            self.focus = if at >= bar + 4 { at - 4 } else { 0 };
            if at < bar + 4 { self.scroll = 0; }
        }
        if dn {
            if at < bar {
                if last >= bar { self.focus = bar; }
            } else {
                self.focus = (at + 4).min(last);
            }
        }
        self.reveal();
        if down.intersects(Buttons::A) { self.activate(self.focus) } else { None }
    }

    /// Closes the dropdown. False if there was none.
    pub fn back(&mut self) -> bool {
        self.menu.take().is_some()
    }

    pub fn tap(&mut self, x: i32, y: i32) -> Option<Join> {
        if self.menu.is_some() {
            match (0..SORTS.len()).find(|&i| option_rect(i).contains(x, y)) {
                Some(i) => self.pick(i),
                None => self.menu = None,
            }
            return None;
        }
        let hit = BAR.iter().position(|r| r.contains(x, y)).or_else(|| {
            if y < TOP { return None; }
            let card = (0..self.servers.len()).find(|&i| {
                let c = self.card(i);
                // Only the Join button joins, so a stray tap does nothing.
                Rect::new(c.x, c.y + 188, c.w, 40).contains(x, y)
            });
            card.or_else(|| (self.next.is_some() && self.more().contains(x, y)).then_some(self.servers.len()))
                .map(|i| i + BAR.len())
        })?;
        self.focus = hit;
        self.activate(hit)
    }

    fn pick(&mut self, i: usize) {
        self.menu = None;
        self.filter.sort = SORTS[i].0;
        self.reload();
    }

    fn activate(&mut self, at: usize) -> Option<Join> {
        let public = self.filter.source == Source::Public;
        match at {
            0..=2 => {
                self.filter.source = [Source::Public, Source::Friends, Source::Private][at];
                self.reload();
            }
            3 if public => self.menu = SORTS.iter().position(|s| s.0 == self.filter.sort),
            4 if public => {
                self.filter.hide_full = !self.filter.hide_full;
                self.reload();
            }
            5 => self.reload(),
            _ => {
                let i = at.checked_sub(BAR.len())?;
                if let Some(server) = self.servers.get(i) {
                    return server.join.clone();
                }
                if !self.loading && let Some(cursor) = self.next.take() {
                    self.load(Some(cursor));
                }
            }
        }
        None
    }

    pub fn draw(&self, c: &mut impl DrawTarget) {
        let screen = Rect::new(0, 0, 1280, 720);
        c.set_clip(screen);
        c.rect(screen, BG);

        c.set_clip(Rect::new(0, TOP, 1280, 720 - TOP));
        for (i, server) in self.servers.iter().enumerate() {
            let r = self.card(i);
            if r.y + r.h < TOP || r.y > 720 { continue; }
            let focused = self.focus == BAR.len() + i;
            panel(c, r, CARD, focused);
            let shown = server.playing.min(8);
            for n in 0..shown {
                let dot = Rect::new(r.x + 20 + (n % 4) as i32 * 64, r.y + 16 + (n / 4) as i32 * 64, 56, 56);
                c.round_rect(dot, 28, BUTTON, 255);
                if n == 7 && server.playing > 8 {
                    centered(c, &format!("+{}", server.playing - 7), dot, 18, WHITE);
                } else if let Some(image) = server.tokens.get(n as usize).and_then(|t| self.avatars.get(t)) {
                    c.image(image, dot);
                } else {
                    // A head and shoulders in place of the avatar.
                    c.round_rect(Rect::new(dot.x + 19, dot.y + 10, 18, 18), 9, GREY, 255);
                    c.round_rect(Rect::new(dot.x + 12, dot.y + 31, 32, 16), 8, GREY, 255);
                }
            }
            if server.capacity > 0 {
                c.text(&format!("{} of {} people max", server.playing, server.capacity), r.x + 14, r.y + 158, 20, WHITE);
                let track = Rect::new(r.x + 14, r.y + 175, r.w - 28, 6);
                c.round_rect(track, 3, BUTTON, 255);
                let fill = (track.w as u32 * server.playing.min(server.capacity) / server.capacity) as i32;
                if fill > 0 {
                    c.round_rect(Rect::new(track.x, track.y, fill, track.h), 3, WHITE, 255);
                }
            }
            let join = Rect::new(r.x + 14, r.y + 190, r.w - 28, 36);
            let (label, color) = if server.join.is_some() { ("Join", if focused { BLUE } else { BUTTON }) } else { ("Full", BG) };
            c.round_rect(join, 6, color, 255);
            centered(c, label, join, 18, WHITE);
            let title: String = server.title.chars().take(28).collect();
            c.text(&title, r.x + 14, r.y + 238, 14, GREY);
            if server.ping > 0 {
                let ping = format!("{} ms", server.ping);
                let x = r.x + r.w - 14 - c.text_width(&ping, 14);
                c.text(&ping, x, r.y + 238, 14, GREY);
            }
        }
        if self.next.is_some() && !self.loading {
            button(c, self.more(), "Load More", self.focus == BAR.len() + self.servers.len());
        }
        let note = match &self.error {
            Some(error) => Some(error.as_str()),
            None if self.loading => Some("Loading..."),
            None if self.servers.is_empty() => Some("No Servers Found."),
            None => None,
        };
        if let Some(note) = note {
            let y = if self.servers.is_empty() { 300 } else { 680 };
            let area = Rect::new(0, y, 1280, 40);
            c.rect(area, BG);
            centered(c, note, area, 20, GREY);
        }

        c.set_clip(screen);
        c.text("Servers", 40, 40, 30, WHITE);
        c.text("B  Close", 1150, 40, 18, GREY);
        for (i, label) in ["Public", "Friends", "Private"].iter().enumerate() {
            let active = self.filter.source as usize == i;
            panel(c, BAR[i], if active { BLUE } else { BUTTON }, self.focus == i);
            centered(c, label, BAR[i], 18, WHITE);
        }
        if self.filter.source == Source::Public {
            let sort = SORTS.iter().find(|s| s.0 == self.filter.sort).map_or("", |s| s.1);
            c.text("Sort By", 500, 104, 18, WHITE);
            button(c, BAR[3], sort, self.focus == 3);
            panel(c, BAR[4], BG, self.focus == 4);
            let tick = Rect::new(BAR[4].x + 6, BAR[4].y + 12, 20, 20);
            c.round_rect(tick, 4, if self.filter.hide_full { WHITE } else { BUTTON }, 255);
            if self.filter.hide_full {
                c.round_rect(Rect::new(tick.x + 5, tick.y + 5, 10, 10), 2, BG, 255);
            }
            c.text("Exclude Full", tick.x + 30, tick.y + 10, 18, WHITE);
        }
        button(c, BAR[5], "Refresh", self.focus == 5);
        if let Some(at) = self.menu {
            for (i, (_, label)) in SORTS.iter().enumerate() {
                let r = option_rect(i);
                c.rect(r, if i == at { BLUE } else { CARD });
                c.text(label, r.x + 14, r.y + 24, 18, WHITE);
            }
        }
    }
}

fn panel(c: &mut impl DrawTarget, r: Rect, color: u32, focused: bool) {
    if focused {
        c.round_rect(r.grow(3), 10, WHITE, 255);
    }
    c.round_rect(r, 8, color, 255);
}

fn centered(c: &mut impl DrawTarget, text: &str, r: Rect, size: u32, color: u32) {
    let x = r.x + (r.w - c.text_width(text, size)) / 2;
    c.text(text, x, r.y + r.h / 2, size, color);
}

fn button(c: &mut impl DrawTarget, r: Rect, label: &str, focused: bool) {
    panel(c, r, BUTTON, focused);
    centered(c, label, r, 18, WHITE);
}
