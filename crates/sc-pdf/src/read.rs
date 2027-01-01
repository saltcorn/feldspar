//! Reading uploads (TODO-pdf PD6): the text on a PDF's pages, and a picture
//! of one, over `hayro`.
//!
//! Both run in the `pdf-worker` child (§9), since the file is a stranger's.
//!
//! # Text
//!
//! A PDF holds glyphs at positions, not words in order. [`text`] collects
//! every glyph a page draws, invisible ones included (an OCR layer is text
//! drawn invisibly over a scan), with the Unicode its font maps it to, and
//! lays them out again:
//!
//! - **Lines** are glyphs whose baselines are within 40 % of their size of
//!   each other, read top to bottom.
//! - **Spaces** are put where the gap between two glyphs on a line is more
//!   than a tenth of an em, as poppler puts them. Chromium, like most writers, draws no space
//!   glyph between table cells or between words it positions itself, so
//!   without this the cells of a table run together (the prototype's
//!   finding, §4).
//! - **Right-to-left text** is drawn in visual order: an Arabic word's last
//!   letter is its leftmost glyph. A line with right-to-left letters is put
//!   back in reading order by the Unicode bidirectional algorithm's
//!   reordering (UAX #9, rule L2), run over the line's visual order. L2
//!   reverses runs of rising level, and over the levels of a visual line that
//!   gives back the logical order for the cases that matter: right-to-left
//!   words, digits and left-to-right words inside them, and right-to-left
//!   words inside a left-to-right line. Each glyph is kept whole, so a
//!   ligature that stands for two letters is not turned round.
//! - A glyph drawn twice in the same place (fake bold) counts once.
//! - **Presentation forms** (shaped Arabic letters, Latin ligatures) are
//!   read as the letters they show, so a search finds what was typed.
//!
//! A scanned page draws an image and no glyphs, so its text is empty: an
//! application can tell a scan from a page with words on it.
//!
//! # Thumbnails
//!
//! [`thumbnail`] draws one page on white at a width in pixels, the height
//! following the page's shape (its crop box, turned by `/Rotate`), as a PNG.

use hayro::hayro_interpret::font::Glyph;
use hayro::hayro_interpret::hayro_syntax::DecryptionError;
use hayro::hayro_interpret::hayro_syntax::LoadPdfError;
use hayro::hayro_interpret::hayro_syntax::Pdf;
use hayro::hayro_interpret::hayro_syntax::page::Page;
use hayro::hayro_interpret::util::TransformExt as _;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, interpret_page,
};
use hayro::kurbo::{Affine, BezPath, Point, Rect};
use hayro::{RenderCache, RenderSettings};
use sc_error::{Error, Result};
use serde::{Deserialize, Serialize};

use crate::finish::MAX_PAGES;
use crate::sniff::{Kind, sniff};

/// The widest thumbnail, in pixels.
pub const MAX_THUMBNAIL_WIDTH: u32 = 2000;

/// The narrowest thumbnail, in pixels.
pub const MIN_THUMBNAIL_WIDTH: u32 = 16;

/// A thumbnail's height is at most this many times its width: a page as
/// tall as a till receipt is drawn narrower than asked, not 40,000 pixels
/// high.
const MAX_ASPECT: u32 = 4;

/// A gap wider than this share of an em is a space: poppler's
/// `minWordBreakSpace`. Chromium leaves 0.125 em between table cells that are
/// as wide as their text, and its kerning only ever moves glyphs together.
const WORD_GAP: f64 = 0.1;

/// A glyph's text as it was typed. Control characters and the replacement
/// character carry no text (a font that maps glyphs to U+0000, a broken
/// ToUnicode). Presentation forms, which Chromium's fonts map shaped glyphs
/// to (Arabic initial, medial and final forms, Hebrew with points, Latin
/// ligatures such as "ﬁ"), are taken back to the letters they show, so the
/// text is found by a search for what was typed.
fn unshaped(text: &str) -> String {
    use unicode_normalization::char::decompose_compatible;
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() || c == '\u{fffd}' {
            continue;
        }
        if matches!(c, '\u{fb00}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}') {
            decompose_compatible(c, |d| {
                if !d.is_control() {
                    out.push(d);
                }
            });
        } else {
            out.push(c);
        }
    }
    out
}

/// The text of one page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageText {
    /// Its number, from 1.
    pub page: usize,
    /// Its text: lines separated by `\n`. Empty for a page with no text on
    /// it, such as a scan.
    pub text: String,
}

/// A page drawn as a PNG.
#[derive(Debug, Clone)]
pub struct Thumbnail {
    /// The PNG's bytes.
    pub png: Vec<u8>,
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
}

/// Open `bytes` for reading, or say what they are instead.
fn open(bytes: &[u8]) -> Result<Pdf> {
    match sniff(bytes) {
        Kind::Pdf => {}
        kind
        @ (Kind::Word | Kind::Excel | Kind::PowerPoint | Kind::OpenDocument | Kind::Office) => {
            return Err(Error::invalid(kind.refusal()));
        }
        Kind::Empty => return Err(Error::invalid("the file is empty")),
        kind => {
            return Err(Error::invalid(format!(
                "this is {}, not a PDF",
                kind.description()
            )));
        }
    }
    Pdf::new(bytes.to_vec()).map_err(|e| match e {
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) => {
            Error::invalid("the PDF needs a password to open, so it cannot be read")
        }
        LoadPdfError::Decryption(e) => Error::invalid(format!(
            "the PDF is encrypted in a way that cannot be read ({e})"
        )),
        LoadPdfError::Invalid => Error::invalid("the PDF is too damaged to read"),
    })
}

/// The pages `wanted` (from 1) of a document of `count`, or all of them.
fn chosen(wanted: Option<&[usize]>, count: usize) -> Result<Vec<usize>> {
    let Some(wanted) = wanted else {
        if count > MAX_PAGES {
            return Err(Error::invalid(format!(
                "the PDF has {count} pages, and text is read from at most {MAX_PAGES} at a time; \
                 name the pages with `pages`"
            )));
        }
        return Ok((1..=count).collect());
    };
    if wanted.len() > MAX_PAGES {
        return Err(Error::invalid(format!(
            "{} pages were asked for, and text is read from at most {MAX_PAGES} at a time",
            wanted.len()
        )));
    }
    for &page in wanted {
        if page == 0 || page > count {
            return Err(Error::invalid(format!(
                "there is no page {page}: the PDF has {count} page{}",
                if count == 1 { "" } else { "s" }
            )));
        }
    }
    Ok(wanted.to_vec())
}

/// The text of the pages `pages` (from 1) of `bytes`, or of every page.
pub fn text(bytes: &[u8], pages: Option<&[usize]>) -> Result<Vec<PageText>> {
    let pdf = open(bytes)?;
    let all = pdf.pages();
    let chosen = chosen(pages, all.len())?;
    let cache = InterpreterCache::new();
    let mut out = Vec::with_capacity(chosen.len());
    for number in chosen {
        let page = &all[number - 1];
        out.push(PageText {
            page: number,
            text: page_text(page, &cache),
        });
    }
    Ok(out)
}

/// Draw page `page` (from 1) of `bytes` at `width` pixels, on white, as a
/// PNG. A page more than four times as tall as it is wide is drawn narrower,
/// so that it is at most four times `width` high.
pub fn thumbnail(bytes: &[u8], page: usize, width: u32) -> Result<Thumbnail> {
    if !(MIN_THUMBNAIL_WIDTH..=MAX_THUMBNAIL_WIDTH).contains(&width) {
        return Err(Error::invalid(format!(
            "a thumbnail is {MIN_THUMBNAIL_WIDTH} to {MAX_THUMBNAIL_WIDTH} pixels wide, not {width}"
        )));
    }
    let pdf = open(bytes)?;
    let pages = pdf.pages();
    let count = pages.len();
    if page == 0 || page > count {
        return Err(Error::invalid(format!(
            "there is no page {page}: the PDF has {count} page{}",
            if count == 1 { "" } else { "s" }
        )));
    }
    let page = &pages[page - 1];
    let (page_width, page_height) = page.render_dimensions();
    if !(page_width > 0.0 && page_height > 0.0) {
        return Err(Error::invalid("the page has no size to draw"));
    }
    let (width, height) = fit(width, page_width, page_height);
    let scale = f64::from(width) / f64::from(page_width);

    use hayro::vello_cpu::color::palette::css::WHITE;
    use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
    // `hayro::render` truncates the scaled size to whole pixels, which makes
    // a 300-pixel thumbnail 299 wide as often as not; the same steps with the
    // size given.
    let (w16, h16) = (
        u16::try_from(width).map_err(|_| Error::msg("thumbnail too wide"))?,
        u16::try_from(height).map_err(|_| Error::msg("thumbnail too tall"))?,
    );
    let mut ctx = RenderContext::new(w16, h16);
    let transform = Affine::scale_non_uniform(scale, f64::from(height) / f64::from(page_height))
        * page.initial_transform(true).to_kurbo();
    let cache = RenderCache::new();
    hayro::render_into(
        page,
        &cache,
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &mut ctx,
        transform,
    );
    ctx.flush();
    let mut pixmap = Pixmap::new(ctx.width(), ctx.height());
    ctx.render_with(
        &mut pixmap,
        &mut Resources::default(),
        RasterizerSettings {
            target_init: TargetInit::Clear(WHITE),
            ..Default::default()
        },
    );
    let png = pixmap
        .into_png()
        .map_err(|e| Error::msg(format!("the thumbnail could not be encoded: {e:?}")))?;
    Ok(Thumbnail { png, width, height })
}

/// The pixel size of a page of `page_width` by `page_height` points drawn
/// `width` wide, no taller than [`MAX_ASPECT`] times that.
// Both results are at most `width * MAX_ASPECT` (8000) and not negative.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn fit(width: u32, page_width: f32, page_height: f32) -> (u32, u32) {
    let ratio = f64::from(page_height) / f64::from(page_width);
    let max_height = width * MAX_ASPECT;
    let height = (f64::from(width) * ratio).round();
    if height <= f64::from(max_height) {
        return (width, (height as u32).max(1));
    }
    let narrower = (f64::from(max_height) / ratio).round() as u32;
    (narrower.max(1), max_height)
}

// ---------------------------------------------------------------------------
// Text

/// One glyph drawn, where it was drawn: page space, in points, y down,
/// turned so that its baseline runs along x.
#[derive(Debug, Clone)]
struct Drawn {
    text: String,
    /// Which way its baseline runs on the page, in quarter turns clockwise
    /// from left to right.
    turn: u8,
    /// Its origin on the baseline.
    x: f64,
    y: f64,
    /// Where the next glyph would start.
    end: f64,
    /// Its size: the em, in points.
    size: f64,
}

/// A device that draws nothing and keeps each glyph's text and place.
#[derive(Default)]
struct Collect {
    glyphs: Vec<Drawn>,
}

impl<'a> Device<'a> for Collect {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(
        &mut self,
        run: &hayro::hayro_interpret::font::GlyphRun<'_, 'a>,
        props: DrawProps<'a>,
        _: &DrawMode,
    ) {
        for glyph in run.glyphs() {
            let Some(unicode) = glyph.as_unicode() else {
                continue;
            };
            let text = match unicode {
                hayro::hayro_interpret::hayro_cmap::BfString::Char(c) => c.to_string(),
                hayro::hayro_interpret::hayro_cmap::BfString::String(s) => s,
            };
            // Control characters and the replacement character carry no
            // text (a font that maps glyphs to U+0000, a broken ToUnicode).
            let text = unshaped(&text);
            if text.is_empty() {
                continue;
            }
            // Glyph space is a thousandth of an em.
            let place = props.transform * glyph.transform();
            let origin = place * Point::ZERO;
            let up = place * Point::new(0.0, 1000.0);
            let size = ((up.x - origin.x).powi(2) + (up.y - origin.y).powi(2)).sqrt();
            let advance = match &**glyph {
                Glyph::Outline(g) => g.advance_width(),
                Glyph::Type3(g) => g.advance_width(),
            }
            .map(f64::from)
            .filter(|a| a.is_finite() && *a > 0.0)
            .unwrap_or(500.0);
            let next = place * Point::new(advance, 0.0);
            if !(origin.x.is_finite() && origin.y.is_finite() && size.is_finite()) {
                continue;
            }
            // The baseline's direction, to the nearest quarter turn, and the
            // glyph measured along it and across it.
            let angle = (next.y - origin.y).atan2(next.x - origin.x);
            // atan2 is within ±π, so the quarter turns are -2 to 2, and 0 to 3 after.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let turn = ((angle / std::f64::consts::FRAC_PI_2).round() as i64).rem_euclid(4) as u8;
            let (along, across) = match turn {
                0 => ((1.0, 0.0), (0.0, 1.0)),
                1 => ((0.0, 1.0), (-1.0, 0.0)),
                2 => ((-1.0, 0.0), (0.0, -1.0)),
                _ => ((0.0, -1.0), (1.0, 0.0)),
            };
            let dot = |p: Point, (a, b): (f64, f64)| p.x * a + p.y * b;
            let x = dot(origin, along);
            self.glyphs.push(Drawn {
                text,
                turn,
                x,
                y: dot(origin, across),
                end: dot(next, along).max(x),
                size: size.max(0.1),
            });
        }
    }
}

/// The text of one page.
fn page_text<'a>(page: &Page<'a>, cache: &InterpreterCache<'a>) -> String {
    // Page space with y running down, the page's turn applied: lines read top
    // to bottom as a person sees the page.
    let transform = page.initial_transform(true).to_kurbo();
    let (width, height) = page.render_dimensions();
    let bbox = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));
    let mut context = Context::new(
        transform,
        bbox,
        cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut collect = Collect::default();
    interpret_page(page, &mut context, &mut collect);
    lay_out(collect.glyphs)
}

/// The glyphs of a page, as lines of text: those running the way most of
/// them do first, then those turned another way (a sideways heading, a
/// table turned to fit).
fn lay_out(glyphs: Vec<Drawn>) -> String {
    let mut turns: [Vec<Drawn>; 4] = Default::default();
    for glyph in glyphs {
        turns[usize::from(glyph.turn)].push(glyph);
    }
    turns.sort_by_key(|t| std::cmp::Reverse(t.len()));
    let mut out = String::new();
    for glyphs in turns {
        let text = lines(glyphs);
        if text.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&text);
    }
    out
}

/// Glyphs whose baselines run the same way, as lines of text.
fn lines(mut glyphs: Vec<Drawn>) -> String {
    glyphs.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let mut lines: Vec<Vec<Drawn>> = Vec::new();
    let mut baseline = f64::NAN;
    let mut size = 0.0f64;
    for glyph in glyphs {
        let same_line =
            !lines.is_empty() && (glyph.y - baseline).abs() <= 0.4 * size.max(glyph.size);
        if same_line {
            if let Some(line) = lines.last_mut() {
                line.push(glyph);
            }
        } else {
            baseline = glyph.y;
            size = glyph.size;
            lines.push(vec![glyph]);
        }
    }
    let mut out = String::new();
    for mut line in lines {
        line.sort_by(|a, b| a.x.total_cmp(&b.x));
        let text = line_text(&line);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(text);
    }
    out
}

/// One line's glyphs, left to right, as text in reading order.
fn line_text(line: &[Drawn]) -> String {
    // Visual order, with spaces where the gaps are.
    let mut units: Vec<String> = Vec::with_capacity(line.len());
    let mut last: Option<&Drawn> = None;
    for glyph in line {
        if let Some(prev) = last {
            // Fake bold: the same glyph again, where it was.
            if prev.text == glyph.text && (glyph.x - prev.x).abs() < 0.1 * glyph.size {
                continue;
            }
            let space = |s: &str| s.chars().all(char::is_whitespace);
            let gap = glyph.x - prev.end;
            if gap > WORD_GAP * prev.size.max(glyph.size)
                && !space(&prev.text)
                && !space(&glyph.text)
            {
                units.push(" ".to_owned());
            }
        }
        let text = if glyph.text.chars().all(char::is_whitespace) {
            // A space glyph after a gap that already made one.
            if units.last().is_some_and(|u| u == " ") {
                last = Some(glyph);
                continue;
            }
            " ".to_owned()
        } else {
            glyph.text.clone()
        };
        units.push(text);
        last = Some(glyph);
    }
    reading_order(units).concat()
}

/// Units of a line in visual order, put in reading order (UAX #9 L2 over
/// the line's own levels). A line with no right-to-left letter is as it is.
fn reading_order(units: Vec<String>) -> Vec<String> {
    use unicode_bidi::{BidiClass, BidiInfo, bidi_class};
    let rtl = units.iter().any(|u| {
        u.chars()
            .any(|c| matches!(bidi_class(c), BidiClass::R | BidiClass::AL))
    });
    if !rtl {
        return units;
    }
    let joined = units.concat();
    let info = BidiInfo::new(&joined, None);
    let mut levels = Vec::with_capacity(units.len());
    let mut at = 0;
    for unit in &units {
        levels.push(info.levels.get(at).map_or(0, |l| l.number()));
        at += unit.len();
    }
    let mut order: Vec<usize> = (0..units.len()).collect();
    let highest = levels.iter().copied().max().unwrap_or(0);
    let lowest_odd = levels
        .iter()
        .copied()
        .filter(|l| l % 2 == 1)
        .min()
        .unwrap_or(highest + 1);
    let mut level = highest;
    while level >= lowest_odd && level > 0 {
        let mut i = 0;
        while i < order.len() {
            if levels[order[i]] >= level {
                let start = i;
                while i < order.len() && levels[order[i]] >= level {
                    i += 1;
                }
                order[start..i].reverse();
            } else {
                i += 1;
            }
        }
        level -= 1;
    }
    let mut units: Vec<Option<String>> = units.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| units[i].take()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visual(s: &str) -> Vec<String> {
        s.chars().map(|c| c.to_string()).collect()
    }

    #[test]
    fn shaped_letters_read_as_typed() {
        // Initial lam, medial teh, final reh; the lam-alef ligature; "ﬁ".
        assert_eq!(unshaped("\u{fedf}\u{fe98}\u{feae}"), "لتر");
        assert_eq!(unshaped("\u{fefb}"), "لا");
        assert_eq!(unshaped("\u{fb01}le"), "file");
        assert_eq!(unshaped("a\u{0}\u{fffd}b"), "ab");
        // Letters that are not presentation forms stay as they are.
        assert_eq!(unshaped("é²"), "é²");
    }

    #[test]
    fn an_arabic_line_drawn_in_visual_order_reads_right_to_left() {
        // "عدد 123", as it is drawn left to right: the digits first, then
        // the word's letters last to first.
        assert_eq!(reading_order(visual("123 ددع")).concat(), "عدد 123");
    }

    #[test]
    fn english_inside_arabic_keeps_its_own_order() {
        assert_eq!(
            reading_order(visual("ادج hello لاق")).concat(),
            "قال hello جدا"
        );
    }

    #[test]
    fn an_arabic_word_inside_english_is_turned_round() {
        assert_eq!(
            reading_order(visual("The word مالس is")).concat(),
            "The word سلام is"
        );
    }

    #[test]
    fn a_ligature_is_not_turned_round() {
        // A lam-alef ligature stands for two letters in logical order.
        let units = vec!["لا".to_owned(), " ".to_owned(), "ب".to_owned()];
        assert_eq!(reading_order(units).concat(), "ب لا");
    }

    #[test]
    fn a_tall_page_is_drawn_narrower() {
        assert_eq!(fit(300, 595.0, 842.0), (300, 425));
        assert_eq!(fit(100, 100.0, 1000.0), (40, 400));
        assert_eq!(fit(300, 842.0, 595.0), (300, 212));
    }

    #[test]
    fn what_is_not_a_pdf_is_named() {
        let e = text(b"", None).unwrap_err().to_string();
        assert!(e.contains("empty"), "{e}");
        let e = text(b"\x89PNG\r\n\x1a\n....", None)
            .unwrap_err()
            .to_string();
        assert!(e.contains("PNG image, not a PDF"), "{e}");
    }
}
