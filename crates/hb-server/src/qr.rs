//! Server-side SVG QR generation.
//!
//! Every QR the product shows is generated HERE from a same-origin payload
//! (join URL, event join URL, TV page, recovery pass). The SVG is crisp
//! monochrome - ink `#14121d` on the card color `#fffaf0` - with a
//! four-module quiet zone, and contains zero external URLs, zero scripts and
//! zero network requests, so the no-external-requests invariant holds by
//! construction.

use qrcode::{EcLevel, QrCode};

/// Quiet zone width in modules (spec 02: four-module quiet zone).
const QUIET_ZONE_MODULES: usize = 4;

const INK: &str = "#14121d";
const CARD: &str = "#fffaf0";

/// Render `payload` as a standalone SVG document (error correction level M).
pub fn svg_for_url(payload: &str) -> Result<String, String> {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::M)
        .map_err(|err| format!("qr encoding failed: {err}"))?;
    let width = code.width();
    let colors: Vec<bool> = code
        .to_colors()
        .into_iter()
        .map(|c| c == qrcode::types::Color::Dark)
        .collect();
    if colors.len() != width * width {
        return Err("qr matrix size mismatch".into());
    }

    // One run-length encoded path per dark horizontal run keeps the SVG tiny
    // and crisp at any zoom level (shape-rendering: crispEdges).
    let quiet = QUIET_ZONE_MODULES;
    let total = width + quiet * 2;
    let mut path = String::new();
    for y in 0..width {
        let row = &colors[y * width..(y + 1) * width];
        let mut x = 0usize;
        while x < width {
            if row[x] {
                let start = x;
                while x < width && row[x] {
                    x += 1;
                }
                let run = x - start;
                // B2: an SVG moveto needs BOTH coordinates - "M<x> <y>" with a
                // space between them. Without it the path reads "M44h2v1h-2z"
                // (a moveto with a single coordinate), which every renderer
                // rejects, so the QR rendered blank.
                path.push_str(&format!("M{} {}h{}v1h-{}z", start + quiet, y + quiet, run, run));
            } else {
                x += 1;
            }
        }
    }

    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {total} {total}\" \n\
              width=\"{total}\" height=\"{total}\" shape-rendering=\"crispEdges\" \n\
              role=\"img\" aria-label=\"QR code\">\n\
           <rect width=\"100%\" height=\"100%\" fill=\"{CARD}\"/>\n\
           <path d=\"{path}\" fill=\"{INK}\"/>\n\
         </svg>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// B2 regression: every run-length segment is a well-formed moveto with TWO
    /// coordinates ("M<x> <y>") followed by the h/v/h closes. The blank-QR bug
    /// emitted "M44h2v1h-2z" (no space), which no SVG renderer accepts.
    #[test]
    fn qr_svg_path_segments_have_two_coordinates() {
        let svg = svg_for_url("http://127.0.0.1:8080/join").expect("qr renders");
        let path = svg
            .split("<path d=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("path d attribute present");
        assert!(!path.is_empty(), "the QR must draw at least one module run");
        // Every segment is exactly M<digits> <digits>h<digits>v1h-<digits>z.
        assert!(
            regex_free::assert_matches(path),
            "path {path:?} does not match (M\\d+ \\d+h\\d+v1h-\\d+z)+"
        );
        // The bug itself: a moveto whose two coordinates ran together.
        assert!(
            !path.contains("h") || path.split('z').filter(|s| !s.is_empty()).all(|s| s.contains(' ')),
            "every moveto carries a space between x and y"
        );
    }

    /// Tiny anchored full-match of `^(M\d+ \d+h\d+v1h-\d+z)+$` without a regex
    /// dependency (the server must not grow deps for one test).
    mod regex_free {
        pub fn assert_matches(path: &str) -> bool {
            fn digits(s: &mut &str) -> bool {
                let before = s.len();
                while let Some(rest) = s.strip_prefix(|c: char| c.is_ascii_digit()) {
                    *s = rest;
                }
                s.len() != before
            }
            fn lit(s: &mut &str, literal: &str) -> bool {
                match s.strip_prefix(literal) {
                    Some(rest) => {
                        *s = rest;
                        true
                    }
                    None => false,
                }
            }
            let mut rest = path;
            let mut segments = 0usize;
            while !rest.is_empty() {
                if !(lit(&mut rest, "M") && digits(&mut rest) && lit(&mut rest, " ") && digits(&mut rest)
                    && lit(&mut rest, "h") && digits(&mut rest) && lit(&mut rest, "v1h-")
                    && digits(&mut rest) && lit(&mut rest, "z"))
                {
                    return false;
                }
                segments += 1;
            }
            segments > 0
        }
    }
}
