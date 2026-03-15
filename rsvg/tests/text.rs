use float_cmp::approx_eq;
use rsvg::{CairoRenderer, Loader};

use rsvg::test_utils::{render_document, setup_font_map};
use rsvg::{test_compare_render_output, test_svg_reference};

// From https://www.w3.org/Style/CSS/Test/Fonts/Ahem/
//
//   > The Ahem font was developed by Todd Fahrner and Myles C. Maxfield to
//   > help test writers develop predictable tests. The units per em is 1000,
//   > the ascent is 800, and the descent is 200, thereby making the em
//   > square exactly square. The glyphs for most characters is simply a box
//   > which fills this square. The codepoints mapped to this full square
//   > with a full advance are the following ranges:
//
// So, ascent is 4/5 of the font-size, descent is 1/5.  Mind the positions below.
test_compare_render_output!(
    ahem_font,
    500,
    500,
    br##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500">
  <text style="font: 50px Ahem;" x="50" y="50" fill="black">abcde</text>
</svg>"##,
    br##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500">
  <rect x="50" y="10" width="250" height="50" fill="black"/>
</svg>"##,
);

test_svg_reference!(
    text_anchor_chunk_806,
    "tests/fixtures/text/bug806-text-anchor-chunk.svg",
    "tests/fixtures/text/bug806-text-anchor-chunk-ref.svg"
);

test_svg_reference!(
    span_bounds_when_offset_by_dx,
    "tests/fixtures/text/span-bounds-when-offset-by-dx.svg",
    "tests/fixtures/text/span-bounds-when-offset-by-dx-ref.svg"
);

// FIXME: Ignored because with the change to render all text as paths, the rendering
// of these is different.
//
// test_svg_reference!(
//     tspan_direction_change_804,
//     "tests/fixtures/text/bug804-tspan-direction-change.svg",
//     "tests/fixtures/text/bug804-tspan-direction-change-ref.svg"
// );

test_svg_reference!(
    unicode_bidi_override,
    "tests/fixtures/text/unicode-bidi-override.svg",
    "tests/fixtures/text/unicode-bidi-override-ref.svg"
);

test_svg_reference!(
    display_none,
    "tests/fixtures/text/display-none.svg",
    "tests/fixtures/text/display-none-ref.svg"
);

test_svg_reference!(
    visibility_hidden,
    "tests/fixtures/text/visibility-hidden.svg",
    "tests/fixtures/text/visibility-hidden-ref.svg"
);

test_svg_reference!(
    visibility_hidden_x_attr,
    "tests/fixtures/text/visibility-hidden-x-attr.svg",
    "tests/fixtures/text/visibility-hidden-ref.svg"
);

test_svg_reference!(
    bounds,
    "tests/fixtures/text/bounds.svg",
    "tests/fixtures/text/bounds-ref.svg"
);

test_svg_reference!(
    bug1109_scaled_text_anchor_middle,
    "tests/fixtures/text/bug1109-scaled-text-anchor-middle.svg",
    "tests/fixtures/text/bug1109-scaled-text-anchor-middle-ref.svg"
);

fn rect(x: f64, y: f64, width: f64, height: f64) -> cairo::Rectangle {
    cairo::Rectangle::new(x, y, width, height)
}

fn rectangle_approx_eq(a: &cairo::Rectangle, b: &cairo::Rectangle) -> bool {
    // FIXME: this is super fishy; shouldn't we be using 2x the epsilon against the width/height
    // instead of the raw coordinates?
    approx_eq!(f64, a.x(), b.x())
        && approx_eq!(f64, a.y(), b.y())
        && approx_eq!(f64, a.width(), b.width())
        && approx_eq!(f64, a.height(), b.height())
}

// Test that the computed geometry of text layers is as expected.
#[test]
fn test_text_layer_geometry() {
    setup_font_map();

    let handle = Loader::new()
        .read_path("tests/fixtures/text/bounds.svg")
        .unwrap_or_else(|e| panic!("could not load: {}", e));

    let renderer = CairoRenderer::new(&handle).test_mode(true);

    let viewport = rect(0.0, 0.0, 600.0, 600.0);

    // tuples of (element_id, ink_rect)
    let cases = vec![
        ("#a", rect(50.0, 60.0, 100.0, 50.0)),
        ("#b", rect(200.0, 60.0, 50.0, 100.0)),
        ("#c", rect(300.0, 60.0, 50.0, 100.0)),
        ("#d", rect(400.0, 60.0, 100.0, 50.0)),
    ];

    for (id, expected_ink_rect) in cases {
        let (ink_rect, _) = renderer.geometry_for_layer(Some(id), &viewport).unwrap();
        assert!(
            rectangle_approx_eq(&ink_rect, &expected_ink_rect),
            "ink_rect: {:?}, expected: {:?}",
            ink_rect,
            expected_ink_rect
        );
    }
}

// textPath on a horizontal line: text should appear at the same position as
// ordinary text rendered at the same coordinates.
//
// The Ahem font has square glyphs: ascent=0.8*size, descent=0.2*size.
// For font-size=50, each glyph is 50x50px, ascent=40, descent=10.
// The path starts at (50, 50) and goes right.  With startOffset=0, the text
// baseline is at y=50 and the glyphs fill x=50..300, y=10..60 for 5 chars.
//
// We compare against a rectangle of the same dimensions.
test_compare_render_output!(
    textpath_on_horizontal_line,
    400,
    100,
    br##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg"
     xmlns:xlink="http://www.w3.org/1999/xlink"
     width="400" height="100">
  <defs>
    <path id="hline" d="M 50,50 L 400,50"/>
  </defs>
  <text style="font: 50px Ahem;" fill="black">
    <textPath xlink:href="#hline">abcde</textPath>
  </text>
</svg>"##,
    br##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="400" height="100">
  <!-- 5 Ahem glyphs, each 50px wide, baseline at y=50, top at y=10 -->
  <rect x="50" y="10" width="250" height="50" fill="black"/>
</svg>"##,
);

// textPath: a <textPath> referencing a nonexistent path should render nothing,
// not crash.
#[test]
fn textpath_missing_ref_renders_nothing() {
    setup_font_map();

    let svg = rsvg::test_utils::load_svg(
        br##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg"
     xmlns:xlink="http://www.w3.org/1999/xlink"
     width="200" height="200">
  <text style="font: 20px Ahem;" fill="black">
    <textPath xlink:href="#doesnotexist">hello</textPath>
  </text>
</svg>"##,
    )
    .unwrap();

    // Should render without panicking; result doesn't need to match anything.
    render_document(
        &svg,
        rsvg::test_utils::SurfaceSize(200, 200),
        |_| {},
        cairo::Rectangle::new(0.0, 0.0, 200.0, 200.0),
    )
    .unwrap();
}

// textPath: glyphs beyond the end of the path should not be rendered.
// Here the path is only 100px long but we try to render 300px worth of text.
// Only the first two characters (100px) should appear.
test_compare_render_output!(
    textpath_clips_at_path_end,
    300,
    100,
    br##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg"
     xmlns:xlink="http://www.w3.org/1999/xlink"
     width="300" height="100">
  <defs>
    <path id="short" d="M 50,50 L 150,50"/>
  </defs>
  <text style="font: 50px Ahem;" fill="black">
    <textPath xlink:href="#short">abcdef</textPath>
  </text>
</svg>"##,
    br##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="300" height="100">
  <!-- Only the first 2 glyphs fit in 100px; ascent=40, descent=10 -->
  <rect x="50" y="10" width="100" height="50" fill="black"/>
</svg>"##,
);

// textPath with text-anchor="middle" and startOffset="50%":
// With a 400px path and 2 Ahem glyphs (each 50px wide, total 100px),
// startOffset=50% puts the anchor at x=250.  text-anchor="middle" shifts
// the text left by half the total width (50px), so glyphs span x=200..300.
test_compare_render_output!(
    textpath_anchor_middle_start_offset_50pct,
    400,
    100,
    br##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg"
     xmlns:xlink="http://www.w3.org/1999/xlink"
     width="400" height="100">
  <defs>
    <path id="hline" d="M 50,50 L 450,50"/>
  </defs>
  <text style="font: 50px Ahem; text-anchor: middle;" fill="black">
    <textPath xlink:href="#hline" startOffset="50%">ab</textPath>
  </text>
</svg>"##,
    br##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="400" height="100">
  <!-- path is 400px (x=50..450), midpoint at x=250.
       2 glyphs * 50px = 100px wide, centred on 250 => x=200..300.
       Ahem ascent=40, descent=10 => y=10..60. -->
  <rect x="200" y="10" width="100" height="50" fill="black"/>
</svg>"##,
);
