//! Arabic for the interface. egui draws characters one by one from left to right, so letters are joined and put in
//! visual order here first. (Subtitles do not need this: DirectWrite does it properly.)
use std::borrow::Cow;
use unicode_bidi::BidiInfo;

/// First code of the presentation forms and how many there are: isolated, final, initial, medial.
fn forms(c: char) -> Option<(u32, u32)> {
    Some(match c {
        'ء' => (0xfe80, 1),
        'آ' => (0xfe81, 2),
        'أ' => (0xfe83, 2),
        'ؤ' => (0xfe85, 2),
        'إ' => (0xfe87, 2),
        'ئ' => (0xfe89, 4),
        'ا' => (0xfe8d, 2),
        'ب' => (0xfe8f, 4),
        'ة' => (0xfe93, 2),
        'ت' => (0xfe95, 4),
        'ث' => (0xfe99, 4),
        'ج' => (0xfe9d, 4),
        'ح' => (0xfea1, 4),
        'خ' => (0xfea5, 4),
        'د' => (0xfea9, 2),
        'ذ' => (0xfeab, 2),
        'ر' => (0xfead, 2),
        'ز' => (0xfeaf, 2),
        'س' => (0xfeb1, 4),
        'ش' => (0xfeb5, 4),
        'ص' => (0xfeb9, 4),
        'ض' => (0xfebd, 4),
        'ط' => (0xfec1, 4),
        'ظ' => (0xfec5, 4),
        'ع' => (0xfec9, 4),
        'غ' => (0xfecd, 4),
        'ف' => (0xfed1, 4),
        'ق' => (0xfed5, 4),
        'ك' => (0xfed9, 4),
        'ل' => (0xfedd, 4),
        'م' => (0xfee1, 4),
        'ن' => (0xfee5, 4),
        'ه' => (0xfee9, 4),
        'و' => (0xfeed, 2),
        'ى' => (0xfeef, 2),
        'ي' => (0xfef1, 4),
        'پ' => (0xfb56, 4),
        'چ' => (0xfb7a, 4),
        'ژ' => (0xfb8a, 2),
        'ک' => (0xfb8e, 4),
        'گ' => (0xfb92, 4),
        'ی' => (0xfbfc, 4),
        _ => return None,
    })
}

fn joins_next(c: char) -> bool {
    c == 'ـ' || forms(c).is_some_and(|f| f.1 == 4)
}
fn joins_previous(c: char) -> bool {
    c == 'ـ' || forms(c).is_some_and(|f| f.1 >= 2)
}

pub fn join(text: &str) -> String {
    // Vowel marks are rare in titles and cannot be placed here, so they are left out.
    let s: Vec<char> = text.chars().filter(|c| !matches!(*c as u32, 0x64b..=0x65f | 0x670)).collect();
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        let before = i > 0 && joins_next(s[i - 1]) && joins_previous(c);
        let alef = match s.get(i + 1) {
            Some('آ') => 0xfef5,
            Some('أ') => 0xfef7,
            Some('إ') => 0xfef9,
            Some('ا') => 0xfefb,
            _ => 0,
        };
        let code = if c == 'ل' && alef != 0 {
            i += 1;
            alef + before as u32
        } else if let Some((first, n)) = forms(c) {
            let after = n == 4 && s.get(i + 1).is_some_and(|c| joins_previous(*c));
            first + before as u32 + 2 * after as u32
        } else {
            c as u32
        };
        out.push(char::from_u32(code).unwrap_or(c));
        i += 1;
    }
    out
}

fn has(text: &str) -> bool {
    text.chars().any(|c| matches!(c as u32, 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff))
}

/// A line to type in that also shows Arabic as it should look: joined and from the right. Arabic is typed and
/// deleted at its end only, as egui does not know where in it the mouse points.
pub fn field(ui: &mut egui::Ui, text: &mut String, hint: &str, width: f32, size: f32) -> egui::Response {
    let font = egui::FontId::proportional(size);
    let arabic = has(text);
    let turned = crate::mirror::turned();
    // Latin letters are typed from the left.
    let at = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(width + 20.0, size * 1.4 + 14.0));
    let latin = turned && !arabic && !text.is_empty();
    let color = ui.visuals().widgets.active.text_color();
    let keep = latin.then(|| crate::mirror::Keep::begin(ui.ctx(), ui.layer_id(), at));
    let empty = text.is_empty();
    let mut show = |ui: &mut egui::Ui| ui
        .scope(|ui| {
            if arabic {
                ui.visuals_mut().text_cursor.stroke.color = egui::Color32::TRANSPARENT;
            }
            let e = egui::TextEdit::singleline(text).hint_text(hint).desired_width(width).margin(egui::vec2(10.0, 7.0)).font(font.clone());
            if arabic { e.text_color(egui::Color32::TRANSPARENT) } else { e }.show(ui)
        })
        .inner;
    let out = if empty { show(ui) } else { crate::lang::typing(|| show(ui)) };
    if let Some(k) = keep {
        k.end(ui.ctx(), out.response.rect, true);
    }
    if has(text) {
        let mut state = out.state.clone();
        // Everything may be marked, to replace it; otherwise typing goes on at the end.
        if state.cursor.char_range().is_none_or(|r| r.is_empty()) {
            let end = egui::text::CCursor::new(text.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ui.ctx(), out.response.id);
        }
        let r = out.text_clip_rect;
        let draw = ui.painter().with_clip_rect(r);
        // Beginning at the right, which is the left before everything is turned over.
        let (from, anchor) = if turned { (r.left_center(), egui::Align2::LEFT_CENTER) } else { (r.right_center(), egui::Align2::RIGHT_CENTER) };
        let at = draw.text(from, anchor, crate::lang::literal(text), font, color);
        if out.response.has_focus() && ui.input(|i| i.time).fract() < 0.6 {
            draw.vline(if turned { at.right() + 1.5 } else { at.left() - 1.5 }, at.y_range(), egui::Stroke::new(1.5_f32, color));
        }
        if out.response.has_focus() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
    out.response
}

/// Text ready for egui. Anything without right-to-left letters is returned unchanged, and so is everything while the
/// interface itself is in Arabic, as all text is looked after then.
pub fn shown(text: &str) -> Cow<'_, str> {
    if !has(text) || crate::lang::on() {
        return Cow::Borrowed(text);
    }
    let lines = text.lines().map(|l| {
        let l = join(l);
        let info = BidiInfo::new(&l, None);
        info.paragraphs.iter().map(|p| info.reorder_line(p, p.range.clone()).into_owned()).collect::<String>()
    });
    Cow::Owned(lines.collect::<Vec<_>>().join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_and_reverses() {
        // ف initial, ي medial, ل medial, م final; then right to left.
        assert_eq!(join("فيلم"), "\u{fed3}\u{fef4}\u{fee0}\u{fee2}");
        assert_eq!(shown("فيلم"), "\u{fee2}\u{fee0}\u{fef4}\u{fed3}");
        // د does not join onwards; لا is one shape.
        assert_eq!(join("دار"), "\u{fea9}\u{fe8d}\u{fead}");
        assert_eq!(join("سلام"), "\u{feb3}\u{fefc}\u{fee1}");
        assert_eq!(join("لا"), "\u{fefb}");
    }

    #[test]
    fn numbers_and_latin_keep_their_direction() {
        assert_eq!(shown("plain text 12"), "plain text 12");
        let s = shown("الحلقة 12").into_owned();
        assert!(s.starts_with("12 "), "{s:?}");
        assert!(shown("فيلم 1.mp4").contains("mp4"));
    }
}
