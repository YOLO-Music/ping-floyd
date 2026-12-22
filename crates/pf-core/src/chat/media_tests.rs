#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::testing::ts::{cases, load, same};
use pf_proto::LinkPreview;
use serde_json::{Value, json};

fn src(link: &str) -> Option<String> {
    image_of(link).and_then(|p| p.src)
}

#[test]
fn image_links_from_any_https_site() {
    let p = image_of("https://www.Example.com/a/b.PNG?ww=320&hh=200").unwrap();
    assert_eq!(p.src.as_deref(), Some("https://www.example.com/a/b.PNG?ww=320&hh=200"));
    assert_eq!((p.host.as_str(), p.w, p.h, p.gif), ("example.com", 320, 200, false));
    assert!(image_of("https://x.io/a.gif").unwrap().gif);
    for page in [
        "http://x.io/a.png",
        "https://x.io/a.svg",
        "https://x.io/page",
        "https://u:p@x.io/a.png",
        "nope",
    ] {
        assert_eq!(image_of(page), None, "{page}");
    }
    // known image hosts with no extension
    assert!(src("https://encrypted-tbn0.gstatic.com/images?q=tbn:x").is_some());
    assert!(src("https://encrypted-tbn0.gstatic.com/other").is_none());
    assert!(src("https://lh3.googleusercontent.com/abc").is_some());
    assert!(src("https://pbs.twimg.com/media/Fx1?format=jpg").is_some());
    assert!(src("https://images.unsplash.com/photo-1").is_some());
    assert!(src("https://images.unsplash.com/").is_none());
}

#[test]
fn gif_sites_and_their_clips() {
    assert_eq!(
        src("https://giphy.com/gifs/cat-dance-AbCdEfGh12").as_deref(),
        Some("https://media.giphy.com/media/AbCdEfGh12/giphy.gif")
    );
    let v = image_of("https://i.imgur.com/abc_1.gifv").unwrap();
    assert_eq!(
        (v.src.as_deref(), v.video, v.gif),
        (Some("https://i.imgur.com/abc_1.mp4"), true, true)
    );
    assert!(image_of("https://media2.giphy.com/media/x/giphy.mp4").unwrap().video);
    assert!(image_of("https://preview.redd.it/x.gif?format=mp4").unwrap().video);
    assert!(
        !image_of("https://cdn.discordapp.com/x.mp4").unwrap().video,
        "a Discord video is looked up, not a clip"
    );
    let k = image_of("https://static.klipy.com/ii/abc/def.webp?gq=%20party%20").unwrap();
    assert_eq!((k.gif, k.q.as_str()), (true, "party"));
    // a GIF page (Tenor's links are pages): asked, never loaded as an image
    let t = image_of("https://tenor.com/view/x-123.gif").unwrap();
    assert_eq!((t.src, t.ask, t.gif), (None, true, true));
    assert!(image_of("https://tenor.com/bA1x2.gif").unwrap().ask);
    assert!(image_of("https://media.tenor.com/x/y.gif").unwrap().src.is_some());
    // a preview site and other pages are never looked up
    assert_eq!(image_of("https://www.youtube.com/watch.mp4"), None);
    assert_eq!(image_of("https://example.com/watch"), None);
    assert!(gif_site("media.giphy.com") && gif_site("giphy.com") && !gif_site("notgiphy.com"));
}

#[test]
fn up_to_four_pictures_each_link_once() {
    let t = "(see https://x.io/1.png). https://x.io/1.png https://x.io/2.jpg https://x.io/p https://x.io/3.gif https://x.io/4.webp https://x.io/5.png";
    let got: Vec<_> = images_in(t).into_iter().map(|p| p.link).collect();
    assert_eq!(
        got,
        [
            "https://x.io/1.png",
            "https://x.io/2.jpg",
            "https://x.io/3.gif",
            "https://x.io/4.webp"
        ]
    );
    assert!(only_links(" https://x.io/1.png\nhttps://x.io/2.png "));
    assert!(!only_links("look https://x.io/1.png"));
    assert!(!only_links("https://x.io/1.png https://x.io/page"));
    assert!(!only_links("hello"));
}

#[test]
fn a_sent_picture_comes_first() {
    let img = ImageVm {
        src: "data:image/gif;base64,R0lG".into(),
        w: Some(10),
        h: Some(20),
    };
    let p = pics_of("https://x.io/a.png", Some(&img));
    assert_eq!(p.len(), 2);
    assert_eq!((p[0].gif, p[0].w, p[0].link.as_str()), (true, 10, ""));
    let svg = ImageVm {
        src: "data:image/svg+xml;base64,AA".into(),
        w: None,
        h: None,
    };
    assert!(pics_of("", Some(&svg)).is_empty(), "only a JPEG or GIF preview");
}

#[test]
fn preview_cards_for_the_first_music_or_video_link() {
    assert_eq!(
        preview_link("x https://example.com https://youtu.be/abc, https://open.spotify.com/t").as_deref(),
        Some("https://youtu.be/abc")
    );
    assert_eq!(preview_link("https://fake-youtube.com/x"), None);
    assert!(preview_host("artist.bandcamp.com") && preview_host("m.soundcloud.com"));
    assert_eq!(preview_look("youtube"), Some(("YouTube", 0x00ff_0000)));
    assert_eq!(preview_look("gif"), None);
}

fn gif_card(thumb: &str) -> PreviewVm {
    PreviewVm::Card(LinkPreview {
        provider: "gif".into(),
        title: None,
        author: None,
        thumb: Some(thumb.into()),
        w: Some(200),
        h: Some(100),
        video: None,
    })
}

#[test]
fn what_a_picture_shows_as_it_loads_fails_or_is_looked_up() {
    let none = |_: &str| false;
    let all = |_: &str| true;
    let png = image_of("https://x.io/a.png").unwrap();
    assert!(matches!(shown(&png, None, none), Shown::Picture { .. }));
    assert_eq!(shown(&png, None, all), Shown::Off, "not a GIF: the placeholder at once");
    // a .gif that isn't one: asked once, then the found GIF, or the placeholder
    let gif = image_of("https://x.io/a.gif").unwrap();
    assert_eq!(shown(&gif, None, all), Shown::Ask("https://x.io/a.gif".into()));
    assert_eq!(shown(&gif, Some(&PreviewVm::Loading), all), Shown::Shimmer);
    let found = gif_card("https://media.tenor.com/f.gif");
    let only_first = |s: &str| s == "https://x.io/a.gif";
    assert_eq!(
        shown(&gif, Some(&found), only_first),
        Shown::Picture {
            src: "https://media.tenor.com/f.gif".into(),
            video: false,
            w: 200,
            h: 100
        }
    );
    assert_eq!(shown(&gif, Some(&found), all), Shown::Off);
    assert_eq!(shown(&gif, Some(&PreviewVm::Unavailable), all), Shown::Off);
    // a page link to look up: no GIF on it, and it is gone (the link text back)
    let page = image_of("https://tenor.com/bA1x2.gif").unwrap();
    assert_eq!(shown(&page, None, none), Shown::Ask(page.link.clone()));
    assert_eq!(shown(&page, Some(&PreviewVm::Unavailable), none), Shown::Gone);
    assert_eq!(
        shown(&page, Some(&gif_card("http://insecure/x.gif")), none),
        Shown::Gone
    );
    assert!(Shown::Gone.text_back() && Shown::Off.text_back() && !Shown::Shimmer.text_back());
}

#[test]
fn a_sent_picture_goes_by_its_files_name() {
    let image = ImageVm {
        src: "data:image/jpeg;base64,AAAA".into(),
        w: None,
        h: None,
    };
    let pics = pics_of("📎 our set (live).jpg (12 KB)\n[file:abc]", Some(&image));
    assert_eq!(pics[0].name, "our set (live).jpg");
}

fn pic_json(p: &crate::chat::Pic) -> Value {
    json!({"link": p.link, "src": p.src, "gif": p.gif, "video": p.video, "ask": p.ask, "q": p.q, "host": p.host, "w": p.w, "h": p.h})
}

#[test]
fn pics_match_the_ts() {
    use crate::chat::media;
    let f = load(include_str!("../../fixtures/pics.json"));
    for (i, o) in cases(&f, "imageOf") {
        let got = media::image_of(i.as_str().unwrap())
            .as_ref()
            .map_or(Value::Null, pic_json);
        same!(got, o, "imageOf {i}");
    }
    for (i, o) in cases(&f, "imagesIn") {
        let got: Vec<Value> = media::images_in(i.as_str().unwrap()).iter().map(pic_json).collect();
        same!(json!(got), o, "imagesIn {i}");
    }
    for (i, o) in cases(&f, "previewHost") {
        assert_eq!(media::preview_host(i.as_str().unwrap()), o.as_bool().unwrap(), "{i}");
    }
}
