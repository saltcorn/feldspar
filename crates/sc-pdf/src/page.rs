//! The `page` option: paper size, orientation and margins (TODO-pdf §5.2).

use sc_error::{Error, Result};
use serde_json::Value as Json;

const MM_PER_INCH: f64 = 25.4;

/// Margins, in inches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Margins {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

impl Margins {
    /// The same margin on every side.
    pub fn all(inches: f64) -> Margins {
        Margins {
            top: inches,
            right: inches,
            bottom: inches,
            left: inches,
        }
    }
}

/// The page a document is printed on, in inches — what Chromium's
/// `printToPDF` takes. An `@page` rule in the document's CSS wins over it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSetup {
    /// The paper's width, upright.
    pub width: f64,
    /// The paper's height, upright.
    pub height: f64,
    /// Whether it is turned on its side.
    pub landscape: bool,
    pub margins: Margins,
}

impl Default for PageSetup {
    /// A4 with v1's 2 cm margins.
    fn default() -> PageSetup {
        PageSetup {
            width: 210.0 / MM_PER_INCH,
            height: 297.0 / MM_PER_INCH,
            landscape: false,
            margins: Margins::all(20.0 / MM_PER_INCH),
        }
    }
}

/// The paper sizes known by name, in millimetres, upright.
const SIZES: &[(&str, f64, f64)] = &[
    ("A3", 297.0, 420.0),
    ("A4", 210.0, 297.0),
    ("A5", 148.0, 210.0),
    ("Letter", 215.9, 279.4),
    ("Legal", 215.9, 355.6),
    ("Tabloid", 279.4, 431.8),
];

/// A CSS length (`2cm`, `20mm`, `1in`, `72pt`, `96px`, or `0`) in inches.
fn length(value: &Json, what: &str) -> Result<f64> {
    let bad = || {
        Error::invalid(format!(
            "`{what}` is a length with its unit, as CSS writes one — `2cm`, `15mm`, `1in`, \
             `72pt` or `0` — not {value}"
        ))
    };
    let inches = match value {
        Json::Number(n) if n.as_f64() == Some(0.0) => 0.0,
        Json::String(text) => {
            let text = text.trim();
            if text == "0" {
                0.0
            } else {
                let split = text
                    .find(|c: char| c.is_ascii_alphabetic())
                    .ok_or_else(bad)?;
                let (number, unit) = text.split_at(split);
                let number: f64 = number.trim().parse().map_err(|_| bad())?;
                let per_inch = match unit.to_ascii_lowercase().as_str() {
                    "in" => 1.0,
                    "cm" => MM_PER_INCH / 10.0,
                    "mm" => MM_PER_INCH,
                    "pt" => 72.0,
                    "pc" => 6.0,
                    "px" => 96.0,
                    _ => return Err(bad()),
                };
                number / per_inch
            }
        }
        _ => return Err(bad()),
    };
    if !inches.is_finite() || inches < 0.0 {
        return Err(bad());
    }
    Ok(inches)
}

impl PageSetup {
    /// Read the `page` option: absent or `null` is the default; otherwise
    /// `{ size, landscape, margin }`, each optional. `size` is a name (`A4`,
    /// `Letter`, …) or `{ width, height }`; `margin` one length, or
    /// `{ top, right, bottom, left }` with 2 cm for a side left out.
    pub fn from_option(value: Option<&Json>) -> Result<PageSetup> {
        let mut setup = PageSetup::default();
        let options = match value {
            None | Some(Json::Null) => return Ok(setup),
            Some(Json::Object(options)) => options,
            Some(other) => {
                return Err(Error::invalid(format!(
                    "`page` is `{{ size, landscape, margin }}`, not {other}"
                )));
            }
        };
        for (key, value) in options {
            match key.as_str() {
                "size" => match value {
                    Json::String(name) => {
                        let (_, width, height) = SIZES
                            .iter()
                            .find(|(known, ..)| known.eq_ignore_ascii_case(name))
                            .ok_or_else(|| {
                                let names: Vec<&str> = SIZES.iter().map(|(n, ..)| *n).collect();
                                Error::invalid(format!(
                                    "`page.size` `{name}` is not a paper size this knows ({}); \
                                     give `{{ width, height }}` for another",
                                    names.join(", ")
                                ))
                            })?;
                        setup.width = width / MM_PER_INCH;
                        setup.height = height / MM_PER_INCH;
                    }
                    Json::Object(size) => {
                        if let Some(other) = size
                            .keys()
                            .find(|k| !matches!(k.as_str(), "width" | "height"))
                        {
                            return Err(Error::invalid(format!(
                                "`page.size` takes `width` and `height`, not `{other}`"
                            )));
                        }
                        let side = |name: &str| -> Result<f64> {
                            let value = size.get(name).ok_or_else(|| {
                                Error::invalid(format!("`page.size` needs its `{name}`"))
                            })?;
                            let inches = length(value, &format!("page.size.{name}"))?;
                            if inches <= 0.0 {
                                return Err(Error::invalid(format!(
                                    "`page.size.{name}` must be more than nothing"
                                )));
                            }
                            Ok(inches)
                        };
                        setup.width = side("width")?;
                        setup.height = side("height")?;
                    }
                    other => {
                        return Err(Error::invalid(format!(
                            "`page.size` is a paper size's name, such as \"A4\", or \
                             `{{ width, height }}`, not {other}"
                        )));
                    }
                },
                "landscape" => {
                    setup.landscape = value.as_bool().ok_or_else(|| {
                        Error::invalid(format!("`page.landscape` is true or false, not {value}"))
                    })?;
                }
                "margin" => {
                    setup.margins = match value {
                        Json::Object(sides) => {
                            let mut margins = PageSetup::default().margins;
                            for (side, value) in sides {
                                let at = match side.as_str() {
                                    "top" => &mut margins.top,
                                    "right" => &mut margins.right,
                                    "bottom" => &mut margins.bottom,
                                    "left" => &mut margins.left,
                                    other => {
                                        return Err(Error::invalid(format!(
                                            "`page.margin` takes `top`, `right`, `bottom` and \
                                             `left`, not `{other}`"
                                        )));
                                    }
                                };
                                *at = length(value, &format!("page.margin.{side}"))?;
                            }
                            margins
                        }
                        other => Margins::all(length(other, "page.margin")?),
                    };
                }
                other => {
                    return Err(Error::invalid(format!(
                        "`page` takes `size`, `landscape` and `margin`, not `{other}`"
                    )));
                }
            }
        }
        let (across, down) = if setup.landscape {
            (setup.height, setup.width)
        } else {
            (setup.width, setup.height)
        };
        let m = setup.margins;
        if m.left + m.right >= across || m.top + m.bottom >= down {
            return Err(Error::invalid(
                "`page.margin` leaves no room on the page for anything",
            ));
        }
        Ok(setup)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn the_default_is_a4_with_2cm_margins() {
        let setup = PageSetup::from_option(None).unwrap();
        assert!(close(setup.width * 25.4, 210.0));
        assert!(close(setup.height * 25.4, 297.0));
        assert!(close(setup.margins.left * 2.54, 2.0));
        assert!(!setup.landscape);
    }

    #[test]
    fn sizes_margins_and_orientation_are_read() {
        let setup = PageSetup::from_option(Some(&json!({
            "size": "letter", "landscape": true, "margin": { "top": "1in", "left": "72pt" }
        })))
        .unwrap();
        assert!(close(setup.width, 8.5));
        assert!(setup.landscape);
        assert!(close(setup.margins.top, 1.0));
        assert!(close(setup.margins.left, 1.0));
        assert!(close(setup.margins.bottom * 2.54, 2.0));
        let setup = PageSetup::from_option(Some(&json!({
            "size": { "width": "100mm", "height": "50mm" }, "margin": 0
        })))
        .unwrap();
        assert!(close(setup.width * 25.4, 100.0));
        assert!(close(setup.margins.right, 0.0));
    }

    #[test]
    fn what_cannot_be_read_is_refused_by_name() {
        for (page, says) in [
            (json!({ "size": "B7" }), "`page.size` `B7`"),
            (json!({ "margin": 2 }), "`page.margin`"),
            (json!({ "margin": "2 furlongs" }), "`page.margin`"),
            (json!({ "colour": "red" }), "not `colour`"),
            (json!({ "margin": "11cm" }), "no room"),
            (json!("A4"), "`page` is"),
        ] {
            let e = PageSetup::from_option(Some(&page)).unwrap_err().to_string();
            assert!(e.contains(says), "{page}: {e}");
        }
    }
}
