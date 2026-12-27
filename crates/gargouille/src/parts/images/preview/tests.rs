//! Which images open together, on which, and what they are called.

use gargouille_model::agent::SessionKey;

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
        files: None,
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
fn a_file_shows_only_in_a_text_that_may_show_some() {
    let folder = std::env::temp_dir().join("work");
    let files = Files {
        folders: [folder.clone()].into(),
        entry: (SessionKey(1), 7),
    };
    let path = folder.join("my shot.png");
    let said = format!(
        "![Shot]({}) ![Web](https://e.com/a.png)",
        gargouille_model::agent::file_uri(&path).unwrap()
    );
    assert_eq!(names(&Gallery::new([text(&said)]).images(0, 0).0), ["Web"]);
    let agents = Gallery::new([Shows::Text {
        text: said.clone().into(),
        home: None,
        files: Some(files.clone()),
    }]);
    let (shown, _) = agents.images(0, 0);
    assert_eq!(names(&shown), ["Shot", "Web"]);
    let file = Origin::Shown {
        path,
        files: files.clone(),
    };
    assert_eq!(shown[0].origin, file);
    assert!(matches!(shown[1].origin, Origin::Web { .. }));
    // One no machine has is a file that can't be read, never an address to ask the web for.
    let none = SharedUri::from("file:///%FF.png");
    assert!(matches!(origin(&none, None, Some(&files)), Origin::Shown { .. }));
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
        #[cfg(not(windows))]
        ("file:///work/my%20shot", None, "my shot"),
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
