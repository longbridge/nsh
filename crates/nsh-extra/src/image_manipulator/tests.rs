use image::{Rgba, RgbaImage};

use super::*;

/// A PNG of `width` × `height` whose top-left pixel is red and the rest
/// blue.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut image = RgbaImage::from_pixel(width, height, Rgba([0, 0, 255, 255]));
    image.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
    let mut bytes = Vec::new();
    DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    bytes
}

fn decoded(file: &PickedFile) -> DynamicImage {
    image::load_from_memory(&file.data).unwrap()
}

fn px(v: i32) -> DevicePixels {
    DevicePixels(v)
}

#[test]
fn an_image_without_actions_is_encoded_again_as_a_jpeg() {
    let file = manipulate(&png(4, 3), &ManipulateRequest::new()).unwrap();
    assert_eq!(file.mime, "image/jpeg");
    assert_eq!(file.name, "image.jpg");
    assert_eq!((file.size.width, file.size.height), (px(4), px(3)));
    assert_eq!(nsh_core::picker::sniff(&file.data), Some("image/jpeg"));
}

#[test]
fn actions_run_in_order() {
    let request = ManipulateRequest::new()
        .action(ImageAction::Crop {
            x: px(0),
            y: px(0),
            width: px(4),
            height: px(2),
        })
        .action(ImageAction::Rotate(Rotation::Quarter))
        .action(ImageAction::Resize {
            width: Some(px(4)),
            height: None,
        })
        .format(ImageFormat::Png)
        .name("avatar.jpeg");
    let file = manipulate(&png(4, 3), &request).unwrap();
    assert_eq!(file.mime, "image/png");
    assert_eq!(file.name, "avatar.png");
    // 4×2, turned to 2×4, scaled to a width of 4 keeping the ratio.
    assert_eq!((file.size.width, file.size.height), (px(4), px(8)));
    let image = decoded(&file);
    assert_eq!((image.width(), image.height()), (4, 8));
}

#[test]
fn rotations_and_flips_move_pixels() {
    let red = |file: &PickedFile| {
        let image = decoded(file).to_rgba8();
        image
            .enumerate_pixels()
            .find(|(_, _, p)| p.0 == [255, 0, 0, 255])
            .map(|(x, y, _)| (x, y))
    };
    let run = |action| {
        let request = ManipulateRequest::new()
            .action(action)
            .format(ImageFormat::Png);
        manipulate(&png(3, 2), &request).unwrap()
    };
    assert_eq!(
        red(&run(ImageAction::Rotate(Rotation::Quarter))),
        Some((1, 0))
    );
    assert_eq!(red(&run(ImageAction::Rotate(Rotation::Half))), Some((2, 1)));
    assert_eq!(
        red(&run(ImageAction::Rotate(Rotation::ThreeQuarters))),
        Some((0, 2))
    );
    assert_eq!(
        red(&run(ImageAction::Flip(FlipAxis::Horizontal))),
        Some((2, 0))
    );
    assert_eq!(
        red(&run(ImageAction::Flip(FlipAxis::Vertical))),
        Some((0, 1))
    );
}

#[test]
fn bad_requests_are_refused() {
    let source = png(4, 4);
    let outside = ManipulateRequest::new().action(ImageAction::Crop {
        x: px(2),
        y: px(2),
        width: px(3),
        height: px(1),
    });
    assert!(matches!(
        manipulate(&source, &outside),
        Err(ImageError::Invalid(_))
    ));
    let no_side = ManipulateRequest::new().action(ImageAction::Resize {
        width: None,
        height: None,
    });
    assert!(matches!(
        manipulate(&source, &no_side),
        Err(ImageError::Invalid(_))
    ));
    let too_wide = ManipulateRequest::new().action(ImageAction::Resize {
        width: Some(px(MAX_DIMENSION + 1)),
        height: None,
    });
    assert!(matches!(
        manipulate(&source, &too_wide),
        Err(ImageError::Invalid(_))
    ));
    let quality = ManipulateRequest::new().quality(Percentage(1.5));
    assert!(matches!(
        manipulate(&source, &quality),
        Err(ImageError::Invalid(_))
    ));
    assert!(matches!(
        manipulate(b"not an image", &ManipulateRequest::new()),
        Err(ImageError::Unsupported(_))
    ));
}

#[test]
fn degrees_make_rotations() {
    assert_eq!(Rotation::from_degrees(90), Some(Rotation::Quarter));
    assert_eq!(Rotation::from_degrees(-90), Some(Rotation::ThreeQuarters));
    assert_eq!(Rotation::from_degrees(540), Some(Rotation::Half));
    assert_eq!(Rotation::from_degrees(0), None);
    assert_eq!(Rotation::from_degrees(45), None);
}

#[test]
fn js_actions_name_one_step() {
    use nsh_core::element::JsError;

    let request = js::request_of(
        vec![
            js::ImageAction::rotate(-90.0),
            js::ImageAction::rotate(360.0),
        ],
        Default::default(),
    )
    .unwrap();
    // A whole turn is no step.
    assert_eq!(
        request.actions,
        [ImageAction::Rotate(Rotation::ThreeQuarters)]
    );
    assert!(matches!(
        js::request_of(vec![js::ImageAction::rotate(45.0)], Default::default()),
        Err(JsError::Range(_))
    ));
    assert!(matches!(
        js::request_of(vec![js::ImageAction::both()], Default::default()),
        Err(JsError::Type(_))
    ));
    assert!(matches!(
        js::request_of(vec![js::ImageAction::default()], Default::default()),
        Err(JsError::Type(_))
    ));
}
