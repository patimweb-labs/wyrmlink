//! What the round moves and how good the way is.
use super::*;
use std::collections::VecDeque;
use wyrmlink_client::{Flow, Sample, Stats};
use wyrmlink_tunnel::engine::Side;
use wyrmlink_tunnel::filter::Refusal;

/// Down and up. Checked for contrast and for colour blindness on every theme.
fn colors() -> [Color32; 2] {
    let c = |r, g, b| Color32::from_rgb(r, g, b);
    match look().kind {
        theme::Kind::Wyrm => [c(0x2b, 0xa3, 0x86), c(0xcf, 0x84, 0x28)],
        theme::Kind::Realm => [c(0x3b, 0x8f, 0xe0), c(0xb9, 0x8a, 0x14)],
        theme::Kind::Vault => [c(0x1f, 0xa5, 0x57), c(0xc4, 0x7a, 0x1c)],
        theme::Kind::Pact => [c(0xd9, 0x64, 0x3f), c(0x5a, 0x8f, 0xd0)],
    }
}
/// Three digits are enough for the eye.
fn number(v: f64) -> String {
    let s = match v {
        v if v >= 99.95 => format!("{v:.0}"),
        v if v >= 9.995 => format!("{v:.1}"),
        _ => format!("{v:.2}"),
    };
    if lang::decimal_point() {
        s
    } else {
        s.replace('.', ",")
    }
}
fn size(bytes: f64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let (mut v, mut unit) = (bytes, 0);
    while v >= 999.5 && unit < 4 {
        v /= 1000.;
        unit += 1;
    }
    match unit {
        0 => format!("{v:.0} B"),
        _ => format!("{} {}", number(v), UNITS[unit]),
    }
}
/// As providers write it, so it can be compared with one's own line.
fn speed(bytes: f32) -> String {
    let bits = bytes as f64 * 8.;
    match bits {
        b if b >= 999_500. => format!("{} Mbit/s", number(b / 1e6)),
        b if b >= 1. => format!("{:.0} kbit/s", (b / 1e3).max(1.)),
        _ => "0 kbit/s".into(),
    }
}
pub fn ms(d: Duration) -> String {
    let v = d.as_secs_f64() * 1000.;
    match v {
        v if v >= 9.95 => format!("{v:.0} ms"),
        v => format!(
            "{} ms",
            number((v * 10.).round() / 10.)
                .trim_end_matches('0')
                .trim_end_matches([',', '.'])
        ),
    }
}
fn percent(v: f32) -> String {
    format!("{:.0} %", v * 100.)
}
pub fn clock(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}
/// Under the name of a partner.
pub fn short(f: &Flow) -> Option<String> {
    let rtt = f.quality.rtt?;
    let rate = f.rate.down + f.rate.up;
    Some(format!("{} · {} · {}", ms(rtt), lost(f), speed(rate)))
}
fn lost(f: &Flow) -> String {
    tf("{} Verlust", &[&percent(f.quality.loss)])
}
/// The slowest partner decides how it feels.
fn worst(s: &Stats, v: &View, host: bool) -> Flow {
    if !host {
        return s.flow(0);
    }
    let all = v.guests.iter().filter(|g| g.connected).map(|g| g.flow);
    all.max_by_key(|f| f.quality.rtt).unwrap_or_default()
}
fn tile(ui: &mut Ui, width: f32, label: &str, value: String, under: String) {
    let (r, resp) = ui.allocate_exact_size(vec2(width, 76.), Sense::hover());
    let said = format!("{}: {value}, {under}", t(label));
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, &said));
    let p = ui.painter();
    p.rect_filled(r, round(9), look().tile);
    let (x, w) = (r.left() + 12., width - 20.);
    let small = || FontId::proportional(12.);
    line(p, pos2(x, r.top() + 16.), w, t(label), small(), look().dim);
    line(p, pos2(x, r.top() + 38.), w, &value, bold(19.), look().text);
    line(p, pos2(x, r.top() + 60.), w, &under, small(), look().dim);
}
pub fn tiles(ui: &mut Ui, v: &View, host: bool, width: f32) {
    let (s, f) = (&v.stats, worst(&v.stats, v, host));
    let q = f.quality;
    let none = || "–".to_owned();
    let relay = v.ping.map(ms).unwrap_or_else(none);
    let all = [
        (
            "Herunter",
            speed(s.total.rate.down),
            tf("Spitze {}", &[&speed(s.peak.down)]),
        ),
        (
            "Hoch",
            speed(s.total.rate.up),
            tf("Spitze {}", &[&speed(s.peak.up)]),
        ),
        (
            "Übertragen",
            size((s.total.received + s.total.sent) as f64),
            clock(s.lasted),
        ),
        (
            "Laufzeit",
            q.rtt.map(ms).unwrap_or_else(none),
            tf("davon zum Relay {}", &[&relay]),
        ),
        (
            "Schwankung",
            q.rtt.map(|_| ms(q.jitter)).unwrap_or_else(none),
            t("je Messung").into(),
        ),
        (
            "Paketverlust",
            q.rtt.map(|_| percent(q.loss)).unwrap_or_else(none),
            t("letzte Minute").into(),
        ),
    ];
    let columns = if width < 400. { 2 } else { 3 };
    let gap = 8.;
    let each = (width - gap * (columns - 1) as f32) / columns as f32;
    for row in all.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (label, value, under) in row {
                tile(ui, each, label, value.clone(), under.clone())
            }
        });
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
}
/// The next round number above, so the scale does not jump around.
fn ceiling(v: f32) -> f32 {
    let base = 10f32.powf(v.max(1e-3).log10().floor());
    [1., 2., 5., 10.]
        .map(|k| k * base)
        .into_iter()
        .find(|c| *c >= v)
        .unwrap_or(v)
}
type Line<'a> = (&'a str, Color32, &'a dyn Fn(&Sample) -> Option<f32>);
/// Five minutes, the newest on the right. Lines share one scale.
fn chart(
    ui: &mut Ui,
    name: &str,
    history: &VecDeque<Sample>,
    lines: &[Line],
    least: f32,
    write: &dyn Fn(f32) -> String,
) {
    // The first minute gets the whole width.
    let span = if history.len() <= 61 { 60. } else { 300. };
    let width = ui.available_width();
    ui.horizontal(|ui| {
        ui.label(title(name, 14.));
        if lines.len() > 1 {
            for (label, color, _) in lines {
                ui.add_space(8.);
                let (r, _) = ui.allocate_exact_size(vec2(14., 14.), Sense::hover());
                let (a, b) = (r.left_center(), r.right_center());
                ui.painter().line_segment([a, b], Stroke::new(2., *color));
                ui.label(RichText::new(t(label)).color(look().dim).size(12.5));
            }
        }
    });
    let (area, resp) = ui.allocate_exact_size(vec2(width, 124.), Sense::hover());
    let values = lines.iter().flat_map(|l| history.iter().filter_map(l.2));
    let top = ceiling(values.fold(least, f32::max));
    let p = ui.painter();
    let small = FontId::proportional(11.5);
    let plot = Rect::from_min_max(area.min + vec2(0., 16.), area.max - vec2(6., 18.));
    let y = |v: f32| plot.bottom() - v / top * plot.height();
    for part in [0., 0.5, 1.] {
        let at = y(top * part);
        p.hline(
            plot.x_range(),
            at,
            Stroke::new(1., look().edge.gamma_multiply(0.6)),
        );
        if part > 0. {
            let at = pos2(plot.left(), at - 1.);
            p.text(
                at,
                Align2::LEFT_BOTTOM,
                write(top * part),
                small.clone(),
                look().dim,
            );
        }
    }
    let below = area.bottom() - 7.;
    let from = if span < 100. {
        tf("vor {} s", &["60"])
    } else {
        t("vor 5 min").into()
    };
    let to = t("jetzt").to_owned();
    for (at, align, text) in [
        (plot.left(), Align2::LEFT_CENTER, &from),
        (plot.right(), Align2::RIGHT_CENTER, &to),
    ] {
        p.text(pos2(at, below), align, text, small.clone(), look().dim);
    }
    let count = history.len();
    let x = |i: usize| plot.right() - (count - 1 - i) as f32 / span * plot.width();
    let inside = p.with_clip_rect(plot.expand2(vec2(6., 6.)));
    for (_, color, value) in lines {
        let mut part = vec![];
        let draw = |part: &mut Vec<Pos2>| {
            if part.len() > 1 {
                inside.add(Shape::line(std::mem::take(part), Stroke::new(2., *color)));
            }
            part.clear();
        };
        for (i, s) in history.iter().enumerate() {
            match value(s) {
                Some(v) => part.push(pos2(x(i), y(v))),
                // A gap is a gap, not a straight line.
                None => draw(&mut part),
            }
        }
        draw(&mut part);
        if let Some(v) = history.back().and_then(value) {
            let at = pos2(plot.right(), y(v));
            inside.circle(at, 4., *color, Stroke::new(2., look().side));
        }
    }
    let Some(mouse) = resp.hover_pos().filter(|_| count > 0) else {
        return;
    };
    let back = ((plot.right() - mouse.x) / plot.width() * span)
        .round()
        .max(0.) as usize;
    if back >= count {
        return;
    }
    let i = count - 1 - back;
    p.vline(x(i), plot.y_range(), Stroke::new(1., look().dim));
    for (_, color, value) in lines {
        if let Some(v) = value(&history[i]) {
            p.circle(pos2(x(i), y(v)), 4., *color, Stroke::new(2., look().side));
        }
    }
    resp.on_hover_ui_at_pointer(|ui| {
        ui.label(RichText::new(tf("vor {} s", &[&back.to_string()])).color(look().dim));
        for (label, _, value) in lines {
            let v = value(&history[i]).map_or("–".into(), write);
            ui.label(format!("{}: {v}", t(label)));
        }
    });
}
pub fn charts(ui: &mut Ui, s: &Stats) {
    let [down, up] = colors();
    let lines: [Line; 2] = [
        ("Herunter", down, &|s| Some(s.rate.down * 8.)),
        ("Hoch", up, &|s| Some(s.rate.up * 8.)),
    ];
    // In bits, as the labels are, so that the scale has round numbers.
    let write = |bits: f32| speed(bits / 8.);
    chart(ui, "Übertragung", &s.history, &lines, 1e5, &write);
    ui.add_space(10.);
    let lines: [Line; 1] = [("Laufzeit", down, &|s| {
        s.rtt.map(|r| r.as_secs_f32() * 1000.)
    })];
    let write = |v: f32| ms(Duration::from_secs_f32(v / 1000.));
    chart(ui, "Laufzeit", &s.history, &lines, 10., &write);
}
fn row(ui: &mut Ui, name: &str, value: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.), Sense::hover());
    let p = ui.painter();
    let font = || FontId::proportional(13.);
    let g = p.layout_no_wrap(value.into(), font(), look().text);
    let w = g.size().x;
    line(
        p,
        r.left_center(),
        r.width() - w - 12.,
        t(name),
        font(),
        look().dim,
    );
    p.galley(
        pos2(r.right() - w, r.center().y - g.size().y / 2.),
        g,
        look().text,
    );
}
fn reason(r: Refusal) -> &'static str {
    match r {
        Refusal::Port => "Port nicht freigegeben",
        Refusal::Address => "Adresse außerhalb der Runde",
        Refusal::Protocol => "Anderes Protokoll",
        Refusal::Unasked => "Antwort ohne Anfrage",
        Refusal::TooMany => "Zu viele Verbindungen",
        Refusal::Malformed | Refusal::Fragment => "Beschädigt oder zerteilt",
    }
}
/// From others first: that is what somebody wants to know.
fn refused(v: &View, side: Side) -> Vec<(&'static str, u64)> {
    let mut all: Vec<(&str, u64)> = vec![];
    for ((_, r), n) in v.numbers.refused.iter().filter(|((s, _), _)| *s == side) {
        match all.iter_mut().find(|a| a.0 == reason(*r)) {
            Some(a) => a.1 += n,
            None => all.push((reason(*r), *n)),
        }
    }
    all.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    all
}
pub fn safety(ui: &mut Ui, v: &View, host: bool) {
    let f = worst(&v.stats, v, host);
    row(ui, "Ende zu Ende", "WireGuard · ChaCha20-Poly1305");
    row(ui, "Weg zum Relay", "QUIC · TLS 1.3 · X25519MLKEM768");
    let age = f
        .handshake
        .map(|h| tf("vor {} s", &[&h.as_secs().to_string()]));
    row(ui, "Schlüssel erneuert", &age.unwrap_or("–".into()));
    row(
        ui,
        "Nicht zu entschlüsseln",
        &v.numbers.undecipherable.to_string(),
    );
    for (side, name) in [
        (Side::There, "Von Mitspielern abgewiesen"),
        (Side::Here, "Hier zurückgehalten"),
    ] {
        let all = refused(v, side);
        let sum: u64 = all.iter().map(|a| a.1).sum();
        row(ui, name, &sum.to_string());
        for (why, n) in all {
            ui.indent((name, why), |ui| row(ui, why, &n.to_string()));
        }
    }
}
/// For asking somebody else for help. Without names, addresses or links.
pub fn report(v: &View, host: bool) -> String {
    let (s, f) = (&v.stats, worst(&v.stats, v, host));
    let rtt = f.quality.rtt.map(ms).unwrap_or("–".into());
    let relay = v.ping.map(ms).unwrap_or("–".into());
    let n = &v.numbers;
    let mut out = format!(
        "WyrmLink {} · {}\nhost: {host}, guests: {}, server: {}\ntime: {}\ndown: {} (max {}), up: {} (max {})\nreceived: {}, sent: {}\nrtt: {rtt}, relay: {relay}, jitter: {}, loss: {}\ntoo large: {}, undecipherable: {}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        v.guests.iter().filter(|g| g.connected).count(),
        v.online,
        clock(s.lasted),
        speed(s.total.rate.down),
        speed(s.peak.down),
        speed(s.total.rate.up),
        speed(s.peak.up),
        size(s.total.received as f64),
        size(s.total.sent as f64),
        ms(f.quality.jitter),
        percent(f.quality.loss),
        n.too_large,
        n.undecipherable,
    );
    let mut all: Vec<_> = n.refused.iter().collect();
    all.sort_by_key(|(k, _)| format!("{k:?}"));
    for ((side, why), n) in all {
        out += &format!("refused {side:?} {why:?}: {n}\n");
    }
    out
}
/// What remains of a round.
pub fn summary(ui: &mut Ui, s: &Stats) {
    row(ui, "Dauer", &clock(s.lasted));
    row(ui, "Empfangen", &size(s.total.received as f64));
    row(ui, "Gesendet", &size(s.total.sent as f64));
    row(ui, "Spitze herunter", &speed(s.peak.down));
    row(ui, "Spitze hoch", &speed(s.peak.up));
    let all: Vec<_> = s.history.iter().filter_map(|s| s.rtt).collect();
    if !all.is_empty() {
        let mean = all.iter().sum::<Duration>() / all.len() as u32;
        row(ui, "Laufzeit zuletzt im Mittel", &ms(mean));
    }
}
#[test]
fn numbers_are_short_and_right() {
    lang::set("en");
    let all = [0., 999., 1000., 1234., 99_960., 1.5e9].map(size);
    assert_eq!(
        all,
        ["0 B", "999 B", "1.00 kB", "1.23 kB", "100 kB", "1.50 GB"]
    );
    assert_eq!(
        [0., 10., 12_500., 1.25e6].map(speed),
        ["0 kbit/s", "1 kbit/s", "100 kbit/s", "10.0 Mbit/s"]
    );
    assert_eq!(ms(Duration::from_micros(1240)), "1.2 ms");
    assert_eq!(ms(Duration::from_millis(3)), "3 ms");
    assert_eq!(ms(Duration::from_millis(48)), "48 ms");
    assert_eq!(
        [0.3, 7., 10., 12., 480.].map(ceiling),
        [0.5, 10., 10., 20., 500.]
    );
}
