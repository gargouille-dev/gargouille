//! Which images open together, on which, and what they are called.

use super::*;

fn alt(url: &str, alt: Option<&str>) -> TextImage {
    TextImage {
        url: url.to_owned().into(),
        alt: alt.map(|alt| alt.to_owned().into()),
    }
}

fn text(said: &str) -> Shows {
    Shows::Text {
        text: said.to_owned().into(),
        home: None,
    }
}

fn names(shown: &[Shown]) -> Vec<&str> {
    shown.iter().map(|image| image.name.as_ref()).collect()
}

#[test]
fn it_opens_on_the_image_activated_among_all_in_order() {
    let gallery = Gallery::new([
        text("![one](https://e.com/a.png)\n\n![two](https://e.com/b.png)\n\n![again](https://e.com/a.png)"),
        text("No image."),
        Shows::Image {
            name: "pasted".into(),
            origin: Origin::File("/a.png".into()),
        },
        text("![three](https://e.com/c.png)"),
    ]);
    let (shown, start) = gallery.images(0, 2);
    assert_eq!(names(&shown), ["one", "two", "again", "pasted", "three"]);
    assert_eq!(start, 2, "the second time an address is there, not the first");
    assert_eq!(shown[0].origin, shown[2].origin);
    assert_eq!(gallery.images(2, 0).1, 3);
    assert_eq!(gallery.images(3, 0).1, 4);
}

#[test]
fn an_image_is_called_by_its_alt_its_file_or_its_host_never_its_address() {
    for (url, said, name) in [
        ("https://e.com/a.png", Some("The button"), "The button"),
        ("https://e.com/shots/after%20fix.png?raw=1", None, "after fix.png"),
        (
            "https://github.com/user-attachments/assets/70356783-b055-466b-9ba7-3d0d759e6758",
            None,
            "github.com",
        ),
        ("https://user@images.example.com:8443", None, "images.example.com:8443"),
    ] {
        assert_eq!(name_of(&alt(url, said)), name, "{url}");
    }
}

#[test]
fn a_file_is_suggested_a_name_it_can_have_with_its_own_extension() {
    for (name, format, file) in [
        ("The button", ImageFormat::Png, "The button.png"),
        ("after.png", ImageFormat::Png, "after.png"),
        ("photo.JPEG", ImageFormat::Jpeg, "photo.JPEG"),
        ("after.png", ImageFormat::Webp, "after.png.webp"),
        ("../../etc/passwd", ImageFormat::Gif, "-..-etc-passwd.gif"),
        ("a: b\n?", ImageFormat::Png, "a- b--.png"),
        ("..", ImageFormat::Png, "image.png"),
    ] {
        assert_eq!(file_name(name, format), file, "{name}");
    }
    assert_eq!(
        file_name(&"é".repeat(400), ImageFormat::Png).chars().count(),
        NAME_CHARS + 4
    );
}
