//! The view an image is shown through in the editor: which window pixel
//! shows which image pixel, fitting, zooming in steps and moving about.

use screen_mark::geometry::Point;
use screen_mark::view::{View, PAN_MARGIN, ZOOM_LEVELS};

/// Views with zooms and offsets of every kind, whole and fractional.
fn views() -> Vec<View> {
    let mut v = Vec::new();
    for zoom in ZOOM_LEVELS.iter().copied().chain([0.37, 0.051, 1.7, 2.5]) {
        for (x, y) in [(0.0, 0.0), (13.0, -7.0), (-40.25, 21.5), (101.0, 0.75)] {
            v.push(View { zoom, x, y });
        }
    }
    v
}

#[test]
fn the_identity_shows_each_pixel_where_it_is() {
    let v = View::IDENTITY;
    assert!(v.is_identity());
    assert_eq!(View::default(), v);
    for i in -5..50 {
        assert_eq!(v.col(i), i);
        assert_eq!(v.row(i), i);
        assert_eq!(v.image_col(i), i);
        assert_eq!(v.image_row(i), i);
    }
    assert_eq!(v.window_area(3, 4, 10, 12), (3, 4, 10, 12));
    assert_eq!(v.covering(3, 4, 10, 12), (3, 4, 10, 12));
}

#[test]
fn every_window_pixel_shows_one_image_pixel_and_the_edges_agree() {
    for v in views() {
        for w in -40..400 {
            let i = v.image_col(w);
            // `w` is at or past where `i` starts, and before where the
            // next one does.
            assert!(v.col(i) <= w && w < v.col(i + 1), "{v:?}, window {w}");
            let j = v.image_row(w);
            assert!(v.row(j) <= w && w < v.row(j + 1), "{v:?}, window row {w}");
        }
        // So a window pixel is in an area exactly when the image pixel it
        // shows is in the image area.
        let (x0, _, x1, _) = v.window_area(20, 0, 57, 1);
        for w in -40..400 {
            let inside = (20..57).contains(&v.image_col(w));
            assert_eq!(inside, (x0..x1).contains(&w), "{v:?}, window {w}");
        }
    }
}

#[test]
fn zoomed_in_every_image_pixel_gets_at_least_one_window_pixel() {
    for v in views().into_iter().filter(|v| v.zoom >= 1.0) {
        for i in -10..200 {
            assert!(v.col(i + 1) > v.col(i), "{v:?}, pixel {i}");
            assert_eq!(v.image_col(v.col(i)), i, "{v:?}, pixel {i}");
        }
    }
}

#[test]
fn covering_takes_in_every_window_pixel_that_averages_a_pixel_of_the_area() {
    for v in views() {
        let (cx0, _, cx1, _) = v.covering(20, 0, 57, 1);
        let (wx0, _, wx1, _) = v.window_area(20, 0, 57, 1);
        assert!(cx0 <= wx0 && cx1 >= wx1, "{v:?}: at least the area");
        for w in -40..400 {
            // What the renderer averages zoomed out: the pixels after the
            // one `w - 1` shows, up to the one `w` shows.
            let averaged = if v.zoom < 1.0 {
                v.image_col(w - 1) + 1..v.image_col(w) + 1
            } else {
                v.image_col(w)..v.image_col(w) + 1
            };
            let touches = averaged.start < 57 && averaged.end > 20;
            if touches {
                assert!((cx0..cx1).contains(&w), "{v:?}, window {w}");
            }
        }
        // A box narrower than a window pixel still covers one.
        let (a, _, b, _) = v.covering(30, 0, 31, 1);
        assert!(b > a, "{v:?}");
    }
}

#[test]
fn image_and_window_positions_convert_both_ways() {
    for v in views() {
        let p = Point::new(123.25, -7.5);
        let back = v.to_image(v.to_window(p));
        assert!((back.x - p.x).abs() < 1e-3 && (back.y - p.y).abs() < 1e-3);
        let (x, y, w, h) = v.rect_to_window((10.0, 20.0, 30.0, 40.0));
        assert_eq!(Point::new(x, y), v.to_window(Point::new(10.0, 20.0)));
        assert_eq!((w, h), (30.0 * v.zoom, 40.0 * v.zoom));
    }
    // A view that can't map anything is taken as the identity.
    let broken = View {
        zoom: 0.0,
        x: 5.0,
        y: 5.0,
    };
    assert_eq!(broken.to_image(Point::new(9.0, 9.0)), Point::new(9.0, 9.0));
    assert_eq!(broken.col(4), 4);
}

#[test]
fn fit_shows_all_of_the_image_in_the_middle_never_enlarged() {
    assert_eq!(
        View::fit((3840, 2160), (1920, 1080)),
        View {
            zoom: 0.5,
            x: 0.0,
            y: 0.0
        }
    );
    assert_eq!(
        View::fit((1600, 600), (800, 600)),
        View {
            zoom: 0.5,
            x: 0.0,
            y: 150.0
        }
    );
    assert_eq!(
        View::fit((200, 100), (800, 600)),
        View {
            zoom: 1.0,
            x: 300.0,
            y: 250.0
        }
    );
    // A tall one: as high as the window, in the middle across.
    let v = View::fit((1000, 3000), (1920, 1080));
    assert_eq!(v.zoom, 0.36);
    assert_eq!((v.x, v.y), (780.0, 0.0));
}

#[test]
fn zoom_steps_through_the_levels_about_a_point_and_stops_at_the_ends() {
    let image = (3840, 2160);
    let window = (1920, 1080);
    let anchor = Point::new(700.0, 400.0);
    let fit = View::fit(image, window);
    let under = fit.to_image(anchor);

    let v = fit.stepped(1, anchor, image, window);
    assert_eq!(v.zoom, 2.0 / 3.0);
    let now = v.to_image(anchor);
    assert!((now.x - under.x).abs() <= 1.0 && (now.y - under.y).abs() <= 1.0);
    // Whole window pixels, so pixel edges don't shimmer.
    assert_eq!((v.x.fract(), v.y.fract()), (0.0, 0.0));

    assert_eq!(fit.stepped(-1, anchor, image, window).zoom, 1.0 / 3.0);
    assert_eq!(fit.stepped(100, anchor, image, window).zoom, 16.0);
    assert_eq!(fit.stepped(-100, anchor, image, window).zoom, 1.0 / 16.0);
    assert_eq!(fit.zoomed(50.0, anchor, image, window).zoom, 16.0);

    // A zoom between two levels steps to the next one along.
    let between = View {
        zoom: 0.37,
        x: 0.0,
        y: 0.0,
    };
    assert_eq!(between.stepped(1, anchor, image, window).zoom, 0.5);
    assert_eq!(between.stepped(-1, anchor, image, window).zoom, 1.0 / 3.0);
}

#[test]
fn the_image_never_leaves_the_window() {
    let window = (1920, 1080);
    // Larger than the window: it covers it, give or take the margin.
    let big = (3840, 2160);
    let v = View {
        zoom: 1.0,
        x: 0.0,
        y: 0.0,
    };
    let far = v.panned(-1e6, -1e6, big, window);
    assert_eq!(
        (far.x, far.y),
        (1920.0 - 3840.0 - PAN_MARGIN, 1080.0 - 2160.0 - PAN_MARGIN)
    );
    let back = v.panned(1e6, 1e6, big, window);
    assert_eq!((back.x, back.y), (PAN_MARGIN, PAN_MARGIN));
    // Smaller: it stays inside, give or take the margin.
    let small = (200, 100);
    let s = View::fit(small, window).panned(1e6, -1e6, small, window);
    assert_eq!((s.x, s.y), (1720.0 + PAN_MARGIN, -PAN_MARGIN));
    // A move within the limits is taken as it is.
    let moved = v.panned(-30.0, -20.0, big, window);
    assert_eq!((moved.x, moved.y), (-30.0, -20.0));
}

#[test]
fn the_zoom_is_said_as_a_whole_percentage() {
    let at = |zoom| {
        View {
            zoom,
            x: 0.0,
            y: 0.0,
        }
        .percent()
    };
    assert_eq!(at(1.0), 100);
    assert_eq!(at(2.0 / 3.0), 67);
    assert_eq!(at(1.0 / 16.0), 6);
    assert_eq!(at(16.0), 1600);
}
