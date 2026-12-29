//! WyrmLink: a private network for one evening of games.
#![cfg_attr(windows, windows_subsystem = "windows")]
mod games;
#[allow(dead_code)]
mod icons;
#[allow(dead_code)]
mod lang;
mod life;
mod shell;
mod stats;
#[allow(dead_code)]
mod theme;
mod update;
#[allow(dead_code)]
mod widgets;
mod window;

use eframe::egui::*;
use lang::{server_text, t, tf};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use theme::{look, round, Tone};
use widgets::*;
use wyrmlink_client::{Cards, Do, Phase, Plan, Session, View};
use wyrmlink_core::round::Info;
use wyrmlink_core::{Invitation, Opening};
use wyrmlink_platform::remote;
use wyrmlink_tunnel::engine::Device;

const LOGO: &[u8] = include_bytes!("../assets/icon.png");
/// Smallest and first size.
const FULL: (Vec2, Vec2) = (vec2(360., 600.), vec2(1140., 740.));

pub type Waker = Arc<Mutex<Option<Context>>>;
pub fn wake(w: &Waker) {
    // Not while the lock is held: the window may be drawing.
    let ctx = w.lock().unwrap().clone();
    if let Some(ctx) = ctx {
        ctx.request_repaint()
    }
}
pub fn profile_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("WYRMLINK_PROFILE") {
        return dir.into();
    }
    let home = if cfg!(windows) { "APPDATA" } else { "HOME" };
    PathBuf::from(std::env::var_os(home).unwrap_or_else(|| ".".into())).join(".wyrmlink")
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
struct Profile {
    name: String,
    server: String,
    /// The word of the server, for hosts.
    #[serde(skip)]
    access: String,
    game: String,
    ports: String,
    hours: u8,
    theme: String,
    language: String,
    /// Closing the window leaves the app running.
    tray: bool,
    /// It was said once where the app has gone.
    tray_known: bool,
    /// Look for new versions.
    updates: bool,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            name: String::new(),
            server: String::new(),
            access: String::new(),
            game: String::new(),
            ports: String::new(),
            hours: 4,
            theme: String::new(),
            language: String::new(),
            tray: true,
            tray_known: false,
            updates: true,
        }
    }
}
impl Profile {
    fn load() -> Self {
        let data = std::fs::read(profile_dir().join("settings.json"));
        let Ok(bytes) = data else {
            return Self::default();
        };
        let Ok(settings) = serde_json::from_slice::<Self>(&bytes) else {
            return Self::default();
        };
        // Migrate only valid profiles that still contain the old password field.
        if serde_json::from_slice::<serde_json::Value>(&bytes)
            .is_ok_and(|v| v.get("access").is_some())
        {
            settings.save();
        }
        settings
    }
    fn save(&self) {
        let dir = profile_dir();
        let _ = std::fs::create_dir_all(&dir);
        let tmp = dir.join(format!("settings.{}.tmp", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let mut new = std::fs::OpenOptions::new();
        new.write(true).create_new(true);

        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut new, 0o600);
        let Ok(data) = serde_json::to_vec_pretty(self) else {
            return;
        };
        let written = new
            .open(&tmp)
            .and_then(|mut f| std::io::Write::write_all(&mut f, &data));
        if written.is_ok() {
            let _ = std::fs::rename(tmp, dir.join("settings.json"));
        }
    }
}
fn notify(title: String, body: String) {
    std::thread::spawn(move || {
        let _ = notify_rust::Notification::new()
            .appname("WyrmLink")
            .icon("wyrmlink")
            .summary(&title)
            .body(&body)
            .show();
    });
}
fn pictures(ctx: &Context) -> [TextureHandle; 2] {
    let smooth = TextureOptions::LINEAR.with_mipmap_mode(Some(TextureFilter::Linear));
    let art = include_bytes!("../assets/valley.png");
    [("Dragon", LOGO), ("Valley", art)].map(|(name, bytes)| {
        let img = image::load_from_memory(bytes).unwrap().to_rgba8();
        let size = [img.width() as usize, img.height() as usize];
        let mut img = ColorImage::from_rgba_unmultiplied(size, &img);
        look().tint(&mut img);
        ctx.load_texture(name, img, smooth)
    })
}
/// Fills `area` with the picture, cutting off what does not fit.
fn cover(p: &Painter, texture: &TextureHandle, area: Rect) {
    let ratio = area.aspect_ratio() / texture.aspect_ratio();
    let size = vec2(ratio.min(1.), (1. / ratio).min(1.));
    let from = pos2((1. - size.x) * 0.3, (1. - size.y) * 0.5);
    let part = Rect::from_min_size(from, size);
    p.image(texture.id(), area, part, Color32::WHITE);
}
fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    life::open(args == ["--tray"])
}

/// The adapter comes from the small program next to this one.
struct Helped;
struct Far(remote::Remote);
impl Cards for Helped {
    type Card = Far;
    async fn open(&self, me: Ipv4Addr, peers: &[Ipv4Addr]) -> anyhow::Result<Far> {
        let name = format!("{}{}", remote::PROGRAM, std::env::consts::EXE_SUFFIX);
        let program = std::env::current_exe()?.with_file_name(name);
        Ok(Far(remote::Remote::open(&program, me, peers).await?))
    }
}
impl Device for Far {
    async fn receive(&self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.receive(buf).await
    }
    async fn send(&self, packet: &[u8]) -> std::io::Result<()> {
        self.0.send(packet).await
    }
}
/// What is on the right while no round is running.
enum Page {
    Start,
    Create,
    Join,
}
/// The answer to an invitation somebody wants to read first.
type Looked = Arc<Mutex<Option<Result<Info, String>>>>;

struct App {
    shell: shell::Shell,
    /// The window is closed, the app goes on.
    hidden: bool,
    quitting: bool,
    /// Frames since the start in the tray.
    frames: u8,
    /// The system starts the app at login.
    at_login: bool,
    normal: window::WindowState,
    logo: Option<TextureHandle>,
    art: Option<TextureHandle>,
    pointers: theme::Pointers,
    profile: Profile,
    settings: bool,
    note: Option<(String, Instant)>,
    news: update::News,
    runtime: tokio::runtime::Runtime,
    waker: Waker,
    page: Page,
    link: String,
    /// The invitation being read, and what it says.
    offer: Option<(Invitation, Looked)>,
    session: Option<(bool, Session)>,
    /// The first link was asked for.
    invited: bool,
    /// Seats already announced.
    asked: Vec<u8>,
}
impl App {
    fn new(shell: shell::Shell) -> anyhow::Result<Self> {
        let profile = Profile::load();
        theme::set(&profile.theme);
        lang::set(&profile.language);
        Ok(Self {
            shell,
            hidden: false,
            quitting: false,
            frames: 0,
            at_login: false,
            normal: window::WindowState::load(),
            logo: None,
            art: None,
            pointers: Default::default(),
            profile,
            settings: false,
            note: None,
            news: update::News::new(),
            runtime: tokio::runtime::Runtime::new()?,
            waker: Default::default(),
            page: Page::Start,
            link: String::new(),
            offer: None,
            session: None,
            invited: false,
            asked: vec![],
        })
    }
    fn say(&mut self, s: String) {
        self.note = Some((s, Instant::now()))
    }
    fn view(&self) -> Option<(bool, View)> {
        let (host, s) = self.session.as_ref()?;
        Some((*host, s.view.borrow().clone()))
    }
    fn plays(&self) -> bool {
        self.view().is_some_and(|(_, v)| v.phase == Phase::Playing)
    }
    fn act(&self, d: Do) {
        if let Some((_, s)) = &self.session {
            let _ = s.act.try_send(d);
        }
    }
    fn begin(&mut self, host: bool, start: impl FnOnce() -> Session) {
        self.leave();
        self.profile.save();
        let _inside = self.runtime.enter();
        let s = start();
        let (mut view, waker) = (s.view.clone(), self.waker.clone());
        tokio::spawn(async move {
            while view.changed().await.is_ok() {
                wake(&waker)
            }
        });
        self.session = Some((host, s));
    }
    /// Dropping the session would end it as well, this is only quicker.
    fn leave(&mut self) {
        self.act(Do::End);
        self.session = None;
        self.offer = None;
        self.link.clear();
        self.invited = false;
        self.asked.clear();
        self.page = Page::Start;
    }
    /// Also without a window: the first link, and guests who wait.
    fn mind(&mut self) {
        let Some((true, v)) = self.view() else { return };
        if v.phase == Phase::Playing && !self.invited {
            self.invited = true;
            self.act(Do::Invite);
        }
        let waiting: Vec<_> = v.guests.iter().filter(|g| !g.approved).collect();
        for g in &waiting {
            if !self.asked.contains(&g.seat) {
                notify(tf("{} möchte mitspielen", &[&g.name]), String::new());
            }
        }
        self.asked = waiting.iter().map(|g| g.seat).collect();
    }

    fn frame(&mut self, ui: &mut Ui) {
        self.normal.rescue(ui.ctx());
        self.normal.observe(ui.ctx());
        let now = self.view();
        ui.painter().rect_filled(ui.max_rect(), 0., look().bg);
        match now {
            Some((host, v)) if v.phase == Phase::Playing => self.playing(ui, host, v),
            now => self.side(ui, now),
        }
        if self.settings {
            self.settings_dialog(ui.ctx())
        }
        self.updates(ui.ctx());
        self.toast(ui);
        let ctx = ui.ctx().clone();
        self.pointers.apply(&ctx);
    }
    fn toast(&mut self, ui: &Ui) {
        let Some((text, at)) = &self.note else { return };
        if at.elapsed() > Duration::from_secs(5) {
            self.note = None;
            return;
        }
        // An area keeps the width of the text before, so this one says its own.
        let font = TextStyle::Body.resolve(ui.style());
        let galley = (ui.painter()).layout_no_wrap(text.clone(), font, look().text);
        let width = (galley.size().x + 1.).min(ui.ctx().content_rect().width() - 64.);
        Area::new(Id::unique("note"))
            .anchor(Align2::CENTER_BOTTOM, vec2(0., -22.))
            .order(Order::Tooltip)
            .show(ui.ctx(), |ui| {
                Frame::new()
                    .fill(look().tile)
                    .stroke(Stroke::new(1., look().edge))
                    .corner_radius(round(10))
                    .inner_margin(Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.label(text.as_str())
                    })
            });
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
    /// Picture on the left, one thing to do on the right.
    fn side(&mut self, ui: &mut Ui, now: Option<(bool, View)>) {
        let area = ui.max_rect();
        let narrow = area.width() < 760.;
        let cut = if narrow {
            pos2(area.right(), area.top() + 130.)
        } else {
            pos2(area.left() + area.width() * 0.56, area.bottom())
        };
        let art = Rect::from_min_max(area.min, cut);
        let p = ui.painter().with_clip_rect(art);
        if let (Some(a), Some(logo)) = (&self.art, &self.logo) {
            cover(&p, a, art);
            // Darker behind the name.
            let mut mesh = Mesh::default();
            let top = art.bottom() - 220_f32.min(art.height());
            for (x, y, c) in [
                (art.left(), top, Color32::TRANSPARENT),
                (art.right(), top, Color32::TRANSPARENT),
                (art.right(), art.bottom(), look().bg),
                (art.left(), art.bottom(), look().bg),
            ] {
                mesh.colored_vertex(pos2(x, y), c);
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            p.add(mesh);
            let size = if narrow { 48. } else { 66. };
            let at = art.left_bottom() + vec2(36., -size - if narrow { 14. } else { 44. });
            let whole = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
            let place = Rect::from_min_size(at, Vec2::splat(size));
            p.image(logo.id(), place, whole, Color32::WHITE);
            let x = place.right() + 18.;
            let y = place.center().y;
            let width = art.right() - x - 16.;
            let text = look().text;
            line(&p, pos2(x, y - 12.), width, "WyrmLink", bold(28.), text);
            let under = t("Privates Netz für den Spieleabend");
            let font = FontId::proportional(14.5);
            line(&p, pos2(x, y + 18.), width, under, font, text);
        }
        let rest = if narrow {
            Rect::from_min_max(pos2(area.left(), cut.y), area.max)
        } else {
            Rect::from_min_max(pos2(cut.x, area.top()), area.max)
        };
        look().backdrop(ui.painter(), rest);
        let inner = rest.shrink2(vec2(if narrow { 24. } else { 40. }, 24.));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                let width = ui.available_width();
                ui.set_width(width);
                if !narrow && !matches!(self.page, Page::Create) {
                    ui.add_space((inner.height() * 0.14).max(0.));
                }
                match (now, &self.page) {
                    (Some((_, v)), _) if v.phase == Phase::Ended => self.over(ui, v, width),
                    (Some((_, v)), _) => self.wait(ui, v, width),
                    (_, Page::Start) => self.start(ui, width),
                    (_, Page::Create) => self.create(ui, width),
                    (_, Page::Join) => self.join(ui, width),
                }
            })
        });
    }
    fn start(&mut self, ui: &mut Ui, width: f32) {
        ui.label(title("Was möchtest du tun?", 26.));
        ui.add_space(12.);
        hint(
            ui,
            "Du startest das Spiel, die anderen spielen bei dir mit.",
        );
        let b = btn(icons::SWORDS, "Runde erstellen", Tone::Primary).width(width);
        if ui.add(b).clicked() {
            self.page = Page::Create
        }
        ui.add_space(16.);
        hint(ui, "Jemand hat dir einen Link geschickt.");
        let b = btn(icons::TICKET, "Einladung öffnen", Tone::On).width(width);
        if ui.add(b).clicked() {
            self.page = Page::Join
        }
        ui.add_space(16.);
        let more = btn(icons::SETTINGS_2, "Einstellungen", Tone::Ghost).width(width);
        if ui.add(more).clicked() {
            self.at_login = shell::login::on(life::PROGRAM);
            self.settings = true;
        }
    }
    fn caption(ui: &mut Ui, s: &str) {
        ui.add_space(4.);
        ui.label(RichText::new(t(s)).color(look().dim).size(13.));
    }
    fn name(&mut self, ui: &mut Ui, width: f32) {
        Self::caption(ui, "Dein Name");
        let value = &mut self.profile.name;
        let place = "So sehen dich die anderen";
        field(ui, "name", icons::USER, value, place, width, false);
    }
    fn create(&mut self, ui: &mut Ui, width: f32) {
        ui.label(title("Runde erstellen", 26.));
        self.name(ui, width);
        Self::caption(ui, "Spiel");
        let p = &mut self.profile;
        let known = games::ALL.iter().find(|g| g.0 == p.game);
        let mut own = known.is_none();
        let shown = known.map_or(t("Eigenes Spiel"), |g| g.0).to_owned();
        choice(ui, "game", &shown, |ui| {
            for (name, ports) in games::ALL {
                if ui.selectable_label(p.game == *name, *name).clicked() {
                    (p.game, p.ports) = ((*name).into(), (*ports).into());
                    own = false;
                }
            }
            if ui.selectable_label(own, t("Eigenes Spiel")).clicked() && !own {
                (p.game, p.ports) = Default::default();
            }
        });
        if own {
            let place = "Name des Spiels";
            field(ui, "own", icons::DICES, &mut p.game, place, width, false);
        }
        Self::caption(ui, "Freigegebene Ports");
        let place = "TCP 25565, UDP 2456";
        field(ui, "ports", icons::LOCK, &mut p.ports, place, width, false);
        hint(
            ui,
            "Nur diese Ports erreichen deine Gäste, sonst nichts auf deinem Rechner.",
        );
        ui.add_space(4.);
        let hours = format!("{} h", p.hours);
        slide(ui, "Endet nach", hours, Slider::new(&mut p.hours, 1..=12));
        Self::caption(ui, "Server");
        let place = "link.example";
        if field(
            ui,
            "server",
            icons::SERVER,
            &mut p.server,
            place,
            width,
            false,
        )
        .changed()
        {
            p.access.clear();
        }
        let place = "Kennwort des Servers";
        field(
            ui,
            "access",
            icons::KEY_ROUND,
            &mut p.access,
            place,
            width,
            true,
        );
        ui.add_space(8.);
        hint(ui, ADAPTER);
        let full = ![&p.name, &p.game, &p.ports, &p.server, &p.access]
            .iter()
            .any(|s| s.trim().is_empty());
        let go = btn(icons::PLAY, "Runde starten", Tone::Primary).width(width);
        if ui.add_enabled(full, go).clicked() {
            let Some(open) = games::read(&self.profile.ports) else {
                return self.say(t("Schreib die Ports so: TCP 25565, UDP 2456").into());
            };
            let Some(server) = wyrmlink_core::server(&self.profile.server) else {
                return self.say(t("Die Adresse des Servers stimmt nicht.").into());
            };
            let p = &self.profile;
            let plan = Plan {
                server,
                access: p.access.clone(),
                name: p.name.trim().into(),
                game: p.game.trim().into(),
                open,
                hours: p.hours,
            };
            self.begin(true, || wyrmlink_client::host(plan, Helped));
        }
        self.back(ui, width);
    }
    fn back(&mut self, ui: &mut Ui, width: f32) {
        let b = btn(icons::X, "Zurück", Tone::Ghost).width(width);
        if ui.add(b).clicked() {
            self.profile.save();
            self.leave()
        }
    }
    /// First what it is about, then the decision.
    fn join(&mut self, ui: &mut Ui, width: f32) {
        let Some((i, looked)) = self.offer.clone() else {
            ui.label(title("Einladung öffnen", 26.));
            ui.add_space(8.);
            let place = "Link einfügen";
            let link = field(
                ui,
                "link",
                icons::TICKET,
                &mut self.link,
                place,
                width,
                false,
            );
            let enter = link.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let some = !self.link.trim().is_empty();
            // Before anything is asked there: whose server is it?
            if let Some(i) = Invitation::read(&self.link) {
                hint(ui, &format!("{}: {}", t("Server"), place_of(&i.server)));
            }
            let b = btn(icons::EYE, "Ansehen", Tone::Primary).width(width);
            if ui.add_enabled(some, b).clicked() || enter && some {
                match Invitation::read(&self.link) {
                    Some(i) => self.look_at(i),
                    None => self.say(t("Der Link ist unvollständig.").into()),
                }
            }
            return self.back(ui, width);
        };
        let answer = looked.lock().unwrap().clone();
        match answer {
            None => {
                ui.horizontal(|ui| {
                    ui.add(Spinner::new().color(look().mint));
                    ui.label(title("Einladung wird gelesen", 20.));
                });
            }
            Some(Err(why)) => {
                ui.label(title("Einladung öffnen", 26.));
                callout(ui, icons::CIRCLE_ALERT, look().red, &server_text(&why));
            }
            Some(Ok(info)) => {
                eyebrow(ui, &info.game);
                let who = tf("{} lädt dich ein", &[&info.host]);
                ui.add(Label::new(title(&who, 26.)).wrap());
                hint(ui, "Den Namen hat niemand geprüft. Tritt nur bei, wenn du den Link von dieser Person bekommen hast.");
                ui.add_space(8.);
                hint(ui, &format!("{}: {}", t("Server"), place_of(&i.server)));
                Self::caption(ui, "Du erreichst dort nur");
                ui.label(RichText::new(games::show(&info.open)).font(bold(16.)));
                self.name(ui, width);
                ui.add_space(8.);
                hint(ui, ADAPTER);
                let b = btn(icons::LOG_IN, "Beitreten", Tone::Primary).width(width);
                let named = wyrmlink_core::round::plain(&self.profile.name);
                if ui.add_enabled(named.is_some(), b).clicked() {
                    let name = named.unwrap_or_default();
                    self.begin(false, || wyrmlink_client::guest(i, name, Helped));
                    return;
                }
            }
        }
        self.back(ui, width);
    }
    fn look_at(&mut self, i: Invitation) {
        let looked = Looked::default();
        self.offer = Some((i.clone(), looked.clone()));
        // It holds the secret of the round, so it does not stay in the field.
        self.link.clear();
        let waker = self.waker.clone();
        self.runtime.spawn(async move {
            let a = wyrmlink_client::look(&i).await.map_err(|e| e.to_string());
            *looked.lock().unwrap() = Some(a);
            wake(&waker);
        });
    }
    fn wait(&mut self, ui: &mut Ui, v: View, width: f32) {
        let asking = v.phase == Phase::Asking;
        let text = match &v.info {
            Some(i) if asking => tf("Warten auf {}", &[&i.host]),
            _ => t("Verbindung wird aufgebaut").into(),
        };
        ui.horizontal(|ui| {
            ui.add(Spinner::new().color(look().mint));
            ui.add(Label::new(title(&text, 20.)).wrap());
        });
        ui.add_space(6.);
        hint(
            ui,
            if asking {
                "Deine Anfrage ist angekommen. Sobald du hineingelassen wirst, geht es los."
            } else {
                ADAPTER
            },
        );
        if asking && !v.check.is_empty() {
            ui.add_space(8.);
            ui.label(RichText::new(t("Prüfnummer")).color(look().dim).size(13.));
            ui.label(RichText::new(&v.check).monospace().size(20.));
            hint(
                ui,
                "Lies sie deinem Gastgeber vor. Bei ihm muss dieselbe Nummer stehen.",
            );
        }
        ui.add_space(8.);
        let b = btn(icons::X, "Abbrechen", Tone::Plain).width(width);
        if ui.add(b).clicked() {
            self.leave()
        }
    }
    fn over(&mut self, ui: &mut Ui, v: View, width: f32) {
        ui.label(title("Runde beendet", 26.));
        ui.add_space(4.);
        if v.end != "Beendet" {
            ui.label(server_text(&v.end));
        }
        if !v.stats.lasted.is_zero() {
            ui.add_space(8.);
            Self::card(ui, |ui, _| stats::summary(ui, &v.stats));
        }
        ui.add_space(10.);
        let b = btn(icons::LOG_OUT, "Zurück", Tone::Primary).width(width);
        if ui.add(b).clicked() {
            self.leave()
        }
    }
    /// A bar at the bottom. Returns the place above it.
    fn bar(ui: &mut Ui, body: impl FnOnce(&mut Ui)) -> Rect {
        let area = ui.max_rect();
        let cut = area.bottom() - 72.;
        let low = Rect::from_min_max(pos2(area.left(), cut), area.max);
        ui.painter().rect_filled(low, 0., look().side);
        look().backdrop(ui.painter(), low);
        look().seam(ui.painter(), low.left_top(), low.right_top());
        let inner = low.shrink2(vec2(18., 16.));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), body)
        });
        Rect::from_min_max(area.min, pos2(area.right(), cut))
    }
    fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui, f32)) {
        let width = ui.available_width() - 38.;
        Frame::new()
            .fill(look().side)
            .stroke(Stroke::new(1., look().edge))
            .corner_radius(round(12))
            .inner_margin(18)
            .show(ui, |ui| {
                ui.set_width(width);
                body(ui, width)
            });
        ui.add_space(12.);
    }
    fn playing(&mut self, ui: &mut Ui, host: bool, v: View) {
        let Some(info) = v.info.clone() else { return };
        let mut end = false;
        let place = Self::bar(ui, |ui| {
            let label = if host {
                "Runde beenden"
            } else {
                "Runde verlassen"
            };
            end = ui.add(btn(icons::LOG_OUT, label, Tone::Off)).clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                icon_label(ui, icons::SIGNAL, 18., look().mint);
                let mut text = t("Über das Relay").to_owned();
                if let Some(p) = v.ping {
                    text += &format!(" · {}", stats::ms(p))
                }
                ui.add(Label::new(RichText::new(text).color(look().dim)).truncate());
            });
        });
        if end {
            // The session stays for its summary.
            return self.act(Do::End);
        }
        let wide = place.width() >= 940.;
        let most = if wide { 1240. } else { 720. };
        let width = (place.width() - 40.).min(most);
        let area = Rect::from_center_size(place.center(), vec2(width, place.height()));
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                ui.set_width(width);
                ui.add_space(20.);
                if !v.online {
                    callout(ui, icons::CIRCLE_ALERT, look().gold, "Server nicht erreichbar. Die Runde endet gleich, wenn er nicht zurückkommt.");
                    ui.add_space(12.);
                }
                if !wide {
                    self.table(ui, host, &v, &info);
                    self.numbers(ui, host, &v);
                    self.safety(ui, host, &v);
                    return;
                }
                let half = (width - 16.) / 2.;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.;
                    let column = Layout::top_down(Align::Min);
                    ui.allocate_ui_with_layout(vec2(half, 0.), column, |ui| {
                        ui.set_width(half);
                        self.table(ui, host, &v, &info);
                        self.safety(ui, host, &v)
                    });
                    ui.allocate_ui_with_layout(vec2(half, 0.), column, |ui| {
                        ui.set_width(half);
                        self.numbers(ui, host, &v)
                    });
                });
            })
        });
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
    /// Who is there and how others get in.
    fn table(&mut self, ui: &mut Ui, host: bool, v: &View, info: &Info) {
        self.head(ui, host, v, info);
        if host {
            self.guests(ui, v);
            self.invitation(ui, v);
        } else {
            Self::card(ui, |ui, _| {
                let state = person_state("Gastgeber", v.connected, &v.stats.flow(0));
                Self::person(ui, &info.host, 0, &state, v.connected, |_| ());
            });
        }
    }
    fn numbers(&mut self, ui: &mut Ui, host: bool, v: &View) {
        Self::card(ui, |ui, width| {
            ui.label(title("Statistik", 17.));
            ui.add_space(4.);
            stats::tiles(ui, v, host, width);
            ui.add_space(12.);
            stats::charts(ui, &v.stats);
        });
    }
    fn safety(&mut self, ui: &mut Ui, host: bool, v: &View) {
        let mut copy = false;
        Self::card(ui, |ui, _| {
            ui.label(title("Sicherheit", 17.));
            stats::safety(ui, v, host);
            ui.add_space(6.);
            let b = btn(icons::COPY, "Bericht kopieren", Tone::Plain);
            copy = ui.add(b).clicked();
            hint(ui, "Der Bericht enthält keine Namen, Adressen oder Links.");
        });
        if copy {
            self.copy(ui, stats::report(v, host))
        }
    }
    /// The address first: it is what people need in the game.
    fn head(&mut self, ui: &mut Ui, host: bool, v: &View, info: &Info) {
        let address = v.address.map(|a| a.to_string()).unwrap_or_default();
        let mut copy = false;
        Self::card(ui, |ui, width| {
            ui.horizontal(|ui| {
                eyebrow(ui, &info.game);
                if let Some(until) = v.until {
                    let s = until.saturating_duration_since(Instant::now()).as_secs();
                    let left = format!("{}:{:02} h", s / 3600, s / 60 % 60);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(tf("Noch {}", &[&left])).color(look().dim));
                    });
                }
            });
            ui.add_space(6.);
            ui.label(
                RichText::new(t("Adresse im Spiel"))
                    .color(look().dim)
                    .size(13.),
            );
            let size = (width / 9.).clamp(24., 40.);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&address).font(bold(size)).color(look().gold));
                ui.add_space(8.);
                copy = ui
                    .add(btn(icons::COPY, "Kopieren", Tone::Primary))
                    .clicked();
            });
            ui.label(RichText::new(games::show(&info.open)).font(bold(14.)));
            hint(
                ui,
                if host {
                    "Diese Adresse geben deine Gäste im Spiel ein. Nur diese Ports sind offen."
                } else {
                    "Gib diese Adresse im Spiel ein."
                },
            );
        });
        if copy {
            self.copy(ui, address)
        }
    }
    fn copy(&mut self, ui: &Ui, text: String) {
        ui.ctx().copy_text(text);
        self.say(t("Kopiert").into());
    }
    /// Colour and words say the same.
    fn person(
        ui: &mut Ui,
        name: &str,
        seat: u8,
        state: &str,
        on: bool,
        buttons: impl FnOnce(&mut Ui),
    ) {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(40.), Sense::hover());
            avatar(ui.painter(), r.center(), 19., name, seat as i64, on);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                buttons(ui);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let (r, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
                    let p = ui.painter();
                    let at = r.left_center() + vec2(4., 0.);
                    let text = look().text;
                    line(p, at - vec2(0., 9.), r.width(), name, bold(15.), text);
                    let color = if on { look().mint } else { look().dim };
                    let font = FontId::proportional(13.);
                    line(p, at + vec2(0., 11.), r.width(), state, font, color);
                });
            });
        });
    }
    fn guests(&mut self, ui: &mut Ui, v: &View) {
        let mut act = vec![];
        Self::card(ui, |ui, width| {
            ui.label(title("Gäste", 17.));
            if v.guests.is_empty() {
                hint(ui, "Noch niemand da. Lade Freunde mit einem Link ein.");
            }
            for g in &v.guests {
                ui.add_space(4.);
                let state = match (g.approved, g.connected) {
                    (false, _) => "möchte mitspielen",
                    (_, true) => "Verbunden",
                    _ => "Verbindet sich",
                };
                let state = person_state(state, g.connected, &g.flow);
                ui.push_id(g.seat, |ui| {
                    Self::person(ui, &g.name, g.seat, &state, g.connected, |ui| {
                        if g.approved {
                            let b = icon_btn(icons::BAN, "Entfernen", Tone::Ghost);
                            if ui.add(b).clicked() {
                                act.push(Do::Remove(g.seat))
                            }
                            return;
                        }
                        if ui
                            .add(icon_btn(icons::X, "Ablehnen", Tone::Plain))
                            .clicked()
                        {
                            act.push(Do::Remove(g.seat))
                        }
                        let b = match width > 420. {
                            true => btn(icons::CHECK, "Hereinlassen", Tone::Primary),
                            false => icon_btn(icons::CHECK, "Hereinlassen", Tone::Primary),
                        };
                        if ui.add(b).clicked() {
                            act.push(Do::Approve(g.seat))
                        }
                    });
                    if !g.approved && !g.check.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(t("Prüfnummer")).color(look().dim).size(13.));
                            ui.label(RichText::new(&g.check).monospace().size(16.));
                        });
                        hint(
                            ui,
                            "Lass dir die Nummer vorlesen. Ist sie anders, hat jemand die Einladung abgefangen: Lehne ab.",
                        );
                    }
                });
            }
        });
        act.into_iter().for_each(|a| self.act(a));
    }
    fn invitation(&mut self, ui: &mut Ui, v: &View) {
        let (mut copy, mut new, mut revoke) = (false, false, false);
        let ready = v.online && !v.pending;
        let full = v.open_links >= wyrmlink_core::round::MAX_LINKS;
        Self::card(ui, |ui, _| {
            ui.label(title("Einladung", 17.));
            hint(ui, "Jeder Link gilt eine Stunde und nur für eine Person.");
            if v.pending && v.online {
                ui.spinner();
            }
            if v.manages_links && ready {
                ui.horizontal_wrapped(|ui| {
                    ui.label(tf("Offene Links: {}", &[&v.open_links.to_string()]));
                    if let Some(end) = v.link_until {
                        let s = end.saturating_duration_since(Instant::now()).as_secs();
                        ui.label(
                            RichText::new(tf("Noch {}", &[&format!("{}:{:02}", s / 60, s % 60)]))
                                .monospace()
                                .color(look().mint),
                        );
                    }
                });
            }
            if full {
                hint(ui, "Zu viele offene Einladungen");
            }
            ui.add_space(4.);
            ui.horizontal_wrapped(|ui| {
                let b = btn(icons::COPY, "Link kopieren", Tone::Primary);
                copy = ui
                    .add_enabled(
                        ready
                            && v.link.is_some()
                            && v.link_until.is_some_and(|end| Instant::now() < end),
                        b,
                    )
                    .clicked();
                let b = btn(icons::PLUS, "Neuer Link", Tone::Plain);
                new = ui.add_enabled(ready && !full, b).clicked();
                if v.manages_links && v.open_links > 0 {
                    revoke = ui
                        .add_enabled(
                            ready,
                            btn(icons::X, "Alle offenen Links sperren", Tone::Off),
                        )
                        .clicked();
                }
            });
        });
        if new {
            self.act(Do::Invite);
        } else if revoke {
            self.act(Do::RevokeLinks);
        }
        // Never shown: a screenshot or a stream would give it away.
        if let Some(l) = v.link.clone().filter(|_| copy) {
            self.copy(ui, l)
        }
    }
    fn settings_dialog(&mut self, ctx: &Context) {
        let before = serde_json::to_string(&self.profile).unwrap_or_default();
        let (closed, _) = modal(ctx, icons::SETTINGS_2, t("Einstellungen"), 460., |ui| {
            let height = (ctx.content_rect().height() - 190.).max(200.);
            ScrollArea::vertical()
                .max_height(height)
                .min_scrolled_height(height.min(520.))
                .show(ui, |ui| {
                    let width = ui.available_width() - 10.;
                    ui.set_width(width);
                    ui.label(RichText::new(t("Design")).color(look().dim).size(13.));
                    Grid::new("themes").spacing(vec2(8., 8.)).show(ui, |ui| {
                        for (i, th) in theme::ALL.iter().enumerate() {
                            if theme_card(ui, th, (width - 8.) / 2.) {
                                self.profile.theme = th.id.into();
                                theme::set(th.id);
                                style(ctx);
                                let [logo, art] = pictures(ctx);
                                (self.logo, self.art) = (Some(logo), Some(art));
                            }
                            if i % 2 == 1 {
                                ui.end_row();
                            }
                        }
                    });
                    ui.label(RichText::new(t("Sprache")).color(look().dim).size(13.));
                    let now = lang::name(&self.profile.language).to_owned();
                    choice(ui, "language", &now, |ui| {
                        for code in std::iter::once("").chain(lang::ALL.iter().map(|l| l.0)) {
                            let on = self.profile.language == code;
                            if ui.selectable_label(on, lang::name(code)).clicked() {
                                self.profile.language = code.into();
                                lang::set(code);
                            }
                        }
                    });
                    ui.add_space(4.);
                    self.life_settings(ui);
                    ui.add_space(6.);
                    self.update_settings(ui);
                });
        });
        if before != serde_json::to_string(&self.profile).unwrap_or_default() {
            self.profile.save()
        }
        if closed {
            self.settings = false
        }
    }
}
fn place_of(server: &str) -> &str {
    server.split_once("://").map_or(server, |s| s.1)
}
fn person_state(state: &str, connected: bool, flow: &wyrmlink_client::Flow) -> String {
    match stats::short(flow).filter(|_| connected) {
        Some(s) => format!("{} · {s}", t(state)),
        None => t(state).into(),
    }
}
const ADAPTER: &str =
    "Für die Runde entsteht ein Netzwerkadapter. Dein System fragt dich dafür nach Erlaubnis.";

#[test]
fn password_stays_out_of_settings() {
    let p = Profile {
        access: "test-secret".into(),
        ..Profile::default()
    };
    assert!(!serde_json::to_string(&p).unwrap().contains("test-secret"));
    let old: Profile = serde_json::from_str(r#"{"access":"test-secret","name":"Mira"}"#).unwrap();
    assert!(old.access.is_empty());
    assert_eq!(old.name, "Mira");
}
