use std::io::Write;

use serde_json::{Value, json};

use super::*;

const IDLE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" fill="#b3202a"/></svg>"##;

/// A pack as small as one can be.
fn small(id: &str) -> Value {
    json!({"format": 1, "id": id, "version": "1.0.0", "name": "Dot", "canvas": {"width": 64, "height": 64},
        "states": {"idle": {"frames": ["idle.svg"], "ms": 200}}})
}

fn put(dir: &Path, files: &[(&str, &[u8])]) {
    for (path, content) in files {
        let to = dir.join(path);
        std::fs::create_dir_all(to.parent().expect("it works")).expect("it works");
        std::fs::write(to, content).expect("it works");
    }
}

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = ::zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, content) in files {
        z.start_file(*name, ::zip::write::SimpleFileOptions::default()).expect("it works");
        z.write_all(content).expect("it works");
    }
    z.finish().expect("it works").into_inner()
}

fn faults(path: &Path) -> String {
    let all = check(path).expect_err("it is refused");
    all.iter().map(said).collect::<Vec<_>>().join("\n")
}

/// A `.capet` file of these, checked: its faults.
fn refused(files: &[(&str, &[u8])]) -> String {
    let dir = tempfile::tempdir().expect("it works");
    let file = dir.path().join("a.capet");
    std::fs::write(&file, zip(files)).expect("it works");
    faults(&file)
}

#[test]
fn the_characters_built_in_hold_to_their_own_rules_and_come_first() {
    let dir = tempfile::tempdir().expect("it works");
    let folders = Folders { yours: vec![], installed: dir.path().join("pets"), made: dir.path().join("made") };
    let all = find(&folders);
    assert_eq!(all.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["anar", "pebble", "fanoos"]);
    for f in &all {
        let files = builtin::files(&f.id).expect("it works");
        let pack = pack::whole(&files, true).unwrap_or_else(|e| panic!("{}: {e:?}", f.id));
        // Each has every state of its own, in both languages, with colours that a look changes.
        assert_eq!(pack.states.len(), state::State::ALL.len(), "{}", f.id);
        assert!(pack.unused.is_empty() && pack.license == "MIT" && pack.publisher == pack::OURS);
        assert!(f.item["names"]["fa"].is_string());
        for p in &pack.palette {
            // A colour of the palette stands somewhere in the art, or changing it would change nothing.
            let at = files.values().filter_map(|c| std::str::from_utf8(c).ok()).filter(|t| t.starts_with("<svg"));
            assert!(at.map(|t| svg::check(t).expect("it works")).any(|s| s.has(&p.color)), "{}: {}", f.id, p.id);
        }
        for l in &pack.looks[1..] {
            assert!(!pack.colors(&json!({"look": l.id})).is_empty(), "{}: {}", f.id, l.id);
        }
        // Nobody else can be it: the same pack elsewhere is refused, but not as its own files.
        assert!(pack::whole(&files, false).is_err());
        assert!(checked(&files).is_ok(), "{}", f.id);
    }
}

#[test]
fn a_folder_and_the_zip_made_of_it_are_one_pack_with_one_hash() {
    let dir = tempfile::tempdir().expect("it works");
    let json = small("dot").to_string();
    let files: &[(&str, &[u8])] =
        &[("pet.json", json.as_bytes()), ("idle.svg", IDLE.as_bytes()), ("README.md", b"hello"), ("extra/a.txt", b"1")];
    put(&dir.path().join("dot"), files);
    let file = dir.path().join("dot.capet");
    // Another order, and what a desktop puts in.
    let mut other = files.to_vec();
    other.reverse();
    other.push(("__MACOSX/._pet.json", b"junk"));
    other.push((".DS_Store", b"junk"));
    std::fs::write(&file, zip(&other)).expect("it works");
    let (a, b) = (check(&dir.path().join("dot")).expect("it works"), check(&file).expect("it works"));
    assert_eq!(a, b);
    assert_eq!(a["sha256"].as_str().expect("it works").len(), 64);
    assert_eq!((&a["id"], &a["files"], &a["falls"]["asks"]), (&json!("dot"), &json!(4), &json!("idle")));
}

#[test]
fn files_that_would_leave_the_folder_or_be_two_of_one_name_are_refused() {
    let json = small("dot").to_string();
    let with = |name: &str| refused(&[("pet.json", json.as_bytes()), ("idle.svg", IDLE.as_bytes()), (name, b"x")]);
    for name in ["../out.svg", "/etc/out.svg", "a/../../out.svg", "C:/out.svg", "a\\out.svg", "con.svg", "a/ ", "x."] {
        assert!(with(name).lines().count() == 1, "{name}: {}", with(name));
    }
    assert!(with("IDLE.svg").contains("capitals"), "{}", with("IDLE.svg"));
    assert!(with("other.svg").contains("does not name it"), "{}", with("other.svg"));
    // Deeper by a folder: the person zipped the folder and not what is in it.
    assert!(refused(&[("dot/pet.json", json.as_bytes())]).contains("the pack begins in dot"));
    let not = tempfile::NamedTempFile::new().expect("it works");
    std::fs::write(not.path(), b"no zip at all").expect("it works");
    assert!(faults(not.path()).contains("zip"));
}

#[cfg(unix)]
#[test]
fn a_link_in_a_pack_is_refused_and_never_followed() {
    let dir = tempfile::tempdir().expect("it works");
    std::fs::write(dir.path().join("secret.svg"), IDLE).expect("it works");
    let pack = dir.path().join("dot");
    put(&pack, &[("pet.json", small("dot").to_string().as_bytes())]);
    std::os::unix::fs::symlink(dir.path().join("secret.svg"), pack.join("idle.svg")).expect("it works");
    assert!(faults(&pack).contains("idle.svg: It is a link"));
    // In a zip too.
    let mut z = ::zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let plain = ::zip::write::SimpleFileOptions::default();
    z.start_file("pet.json", plain).expect("it works");
    z.write_all(small("dot").to_string().as_bytes()).expect("it works");
    z.add_symlink("idle.svg", "../secret.svg", plain).expect("it works");
    let file = dir.path().join("l.capet");
    std::fs::write(&file, z.finish().expect("it works").into_inner()).expect("it works");
    assert!(faults(&file).contains("idle.svg: It is a link"));
}

#[test]
fn a_pack_of_nothing_but_faults_says_some_of_them_and_is_read_no_further() {
    // Thousands of names that fit nowhere: every one a fault of its own.
    let names: Vec<String> = (0..5000).map(|i| format!("a:{i}")).collect();
    let mut all: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
    all.push(("pet.json", b"{}"));
    let dir = tempfile::tempdir().expect("it works");
    let file = dir.path().join("a.capet");
    std::fs::write(&file, zip(&all)).expect("it works");
    assert_eq!(check(&file).expect_err("it is refused").len(), 40);
    // Folders whose names fit nowhere on some system; Windows itself makes none of them.
    if cfg!(unix) {
        let pack = dir.path().join("dot");
        for i in 0..60 {
            std::fs::create_dir_all(pack.join(format!("con.{i}"))).expect("it works");
        }
        assert_eq!(check(&pack).expect_err("it is refused").len(), 40);
    }
    // And folders with nothing wrong but their number.
    let wide = dir.path().join("wide");
    for i in 0..40 {
        for j in 0..40 {
            std::fs::create_dir_all(wide.join(format!("{i}/{j}"))).expect("it works");
        }
    }
    put(&wide, &[("pet.json", small("dot").to_string().as_bytes()), ("idle.svg", IDLE.as_bytes())]);
    assert!(faults(&wide).contains("more than 1024 files and folders"));
}

#[test]
fn a_zip_that_grows_without_end_is_read_no_further_than_the_limit() {
    let zeros = vec![b' '; pack::MOST_SVG as usize + 1];
    let json = small("dot").to_string();
    let said = refused(&[("pet.json", json.as_bytes()), ("idle.svg", &zeros)]);
    assert!(said.contains("idle.svg: It is larger than 256 KB"), "{said}");
    // Each file within its limit, all of them not.
    let big = vec![0u8; pack::MOST_PICTURE as usize];
    let said = refused(&[("extra/1", &big), ("extra/2", &big), ("extra/3", &big), ("extra/4", &big)]);
    assert!(said.contains("more than 24 MB"), "{said}");
    let many: Vec<String> = (0..=pack::MOST_FILES).map(|i| format!("extra/{i}")).collect();
    let many: Vec<(&str, &[u8])> = many.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
    assert!(refused(&many).contains("more than 256 files"));
}

#[test]
fn every_fault_of_a_pet_json_is_said_with_its_place() {
    let not = |change: &dyn Fn(&mut Value)| {
        let mut v = small("dot");
        change(&mut v);
        refused(&[("pet.json", v.to_string().as_bytes()), ("idle.svg", IDLE.as_bytes())])
    };
    type Change = Box<dyn Fn(&mut Value)>;
    let set = |at: &'static str, to: Value| -> Change {
        Box::new(move |v| *v.pointer_mut(at).expect("it is there") = to.clone())
    };
    let add = |key: &'static str, to: Value| -> Change { Box::new(move |v| v[key] = to.clone()) };
    for (change, word) in [
        (set("/format", json!(2)), "needs a newer Code Arena"),
        (set("/format", json!("1")), "format:"),
        (set("/id", json!("Dot")), "id:"),
        (set("/id", json!("none")), "kept for something else"),
        (set("/id", json!("anar")), "built-in"),
        (add("publisher", json!("codearena")), "publisher:"),
        (set("/version", json!("one")), "version:"),
        (set("/name", json!("")), "name:"),
        (set("/canvas/width", json!(4000)), "canvas:"),
        (set("/states", json!({})), "states.idle:"),
        (set("/states/idle/frames", json!([])), "no frames"),
        (set("/states/idle/frames", json!(["../x.svg"])), "states.idle.frames[0]:"),
        (set("/states/idle/frames", json!(["gone.svg"])), "there is no file gone.svg"),
        (set("/states/idle/frames", json!([3])), "there is none"),
        (set("/states/idle/ms", json!(20)), "states.idle.ms:"),
        (add("palette", json!([{"id": "look", "color": "#123456"}])), "palette[0]:"),
        (add("palette", json!([{"id": "a", "color": "red"}])), "palette[0]:"),
        (add("looks", json!([{"id": "a", "colors": {"nose": "#123456"}}])), "nose is no color"),
        (add("sheet", json!({"file": "idle.svg", "columns": 1, "rows": 1, "cell": [1, 1]})), "sheet.file:"),
    ] {
        let said = not(&change);
        assert!(said.contains("pet.json") && said.contains(word), "{word}: {said}");
    }
    let said = refused(&[("pet.json", b"{\"format\": 1,\n oops")]);
    assert!(said.contains("line 2"), "{said}");
}

#[test]
fn what_this_version_does_not_know_is_said_and_passed_over() {
    let mut v = small("dot");
    v["wings"] = json!(2);
    v["palette"] = json!([{"id": "skin", "color": "#111111"}]);
    v["slots"] = json!({"hat": "hat.png"});
    v["states"]["flies"] = json!({"frames": []});
    let dir = tempfile::tempdir().expect("it works");
    put(dir.path(), &[("pet.json", v.to_string().as_bytes()), ("idle.svg", IDLE.as_bytes()), ("hat.png", b"?")]);
    let report = check(dir.path()).expect("it works");
    assert_eq!(report["unused"], json!(["wings", "slots", "states.flies", "palette.skin"]));
}

#[test]
fn an_svg_that_is_more_than_a_drawing_is_refused_with_its_line() {
    let bad = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 9 9\">\n<script/>\n</svg>";
    let said = refused(&[("pet.json", small("dot").to_string().as_bytes()), ("idle.svg", bad.as_bytes())]);
    assert!(said.contains("idle.svg: Line 2"), "{said}");
}

#[test]
fn one_of_your_own_folder_is_listed_as_new_and_one_with_faults_with_them() {
    let dir = tempfile::tempdir().expect("it works");
    let yours = dir.path().join("yours");
    let folders =
        Folders { yours: vec![yours.clone()], installed: dir.path().join("pets"), made: dir.path().join("made") };
    put(&yours.join("dot"), &[("pet.json", small("dot").to_string().as_bytes()), ("idle.svg", IDLE.as_bytes())]);
    put(&yours.join("second"), &[("pet.json", small("dot").to_string().as_bytes()), ("idle.svg", IDLE.as_bytes())]);
    put(&yours.join("bad"), &[("pet.json", b"{}")]);
    put(&yours.join("anar"), &[("pet.json", small("anar").to_string().as_bytes()), ("idle.svg", IDLE.as_bytes())]);
    let all = find(&folders);
    let of = |name: &str| all.iter().find(|f| f.at == Some(yours.join(name))).expect("it works");
    assert!(of("dot").new && of("dot").item["new"] == true && of("dot").item["error"].is_null());
    assert!(of("second").item["error"].as_str().expect("it works").contains("is that of the one in"));
    assert!(of("bad").item["error"].is_string());
    assert!(of("anar").item["error"].as_str().expect("it works").contains("built-in"));
    // It is not drawn before its page was shown, whoever asks.
    let asked = Asked { id: "dot".into(), state: state::State::Idle, px: 64, colors: Value::Null, outline: None };
    let e = strip(&folders, Path::new("never-run"), &asked).expect_err("it is refused");
    assert!(e.why.contains("new here"), "{e:?}");
    // The one built in is taken for its id, never the folder's.
    assert_eq!(locate(&folders, "anar").expect("it works").at, None);
}

#[test]
fn nothing_but_what_was_brought_in_can_be_taken_away() {
    let dir = tempfile::tempdir().expect("it works");
    let yours = dir.path().join("yours");
    let folders =
        Folders { yours: vec![yours.clone()], installed: dir.path().join("pets"), made: dir.path().join("made") };
    put(&yours.join("dot"), &[("pet.json", small("dot").to_string().as_bytes()), ("idle.svg", IDLE.as_bytes())]);
    let other = folders.installed.join("other");
    put(&other, &[("pet.json", small("other").to_string().as_bytes()), ("idle.svg", IDLE.as_bytes())]);
    assert!(remove(&folders, "anar").expect_err("it is refused").why.contains("built in"));
    assert!(remove(&folders, "dot").expect_err("it is refused").why.contains("your own"));
    assert!(remove(&folders, "../yours/dot").is_err());
    remove(&folders, "other").expect("it works");
    assert!(!other.exists() && yours.join("dot").exists());
}

#[test]
fn a_new_character_is_a_pack_without_a_fault() {
    let dir = tempfile::tempdir().expect("it works");
    let at = dir.path().join("my-cat");
    assert_eq!(example(&at), Ok("my-cat".into()));
    let report = check(&at).expect("it works");
    assert_eq!((&report["id"], &report["unused"]), (&json!("my-cat"), &json!([])));
    assert!(example(&at).expect_err("it is refused").contains("not empty"));
    assert_eq!(example(&dir.path().join("My Cat")), Ok("my-pet".into()));
}

#[test]
fn a_program_that_does_not_end_is_ended_and_its_folder_is_gone() {
    // Itself, as a program that would never end: a test that sleeps until it is ended.
    let dir = tempfile::tempdir().expect("it works");
    let program = if cfg!(windows) { return } else { dir.path().join("never") };
    std::fs::write(&program, "#!/bin/sh\nwhile :; do read x < /dev/zero || sleep 1; done\n").expect("it works");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("it works");
    }
    let work = dir.path().join("work");
    let e = child::ask(&program, &work, &json!({"id": "dot"}), Duration::from_millis(50)).err().expect("it works");
    assert!(e[0].why.contains("took longer"), "{e:?}");
    assert_eq!(std::fs::read_dir(&work).expect("it works").count(), 0);
}

#[cfg(feature = "draw")]
mod drawn {
    use super::*;
    use crate::state::State;
    use image::{ImageFormat, Rgba, RgbaImage};

    fn bytes(p: &RgbaImage, kind: ImageFormat) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        p.write_to(&mut out, kind).expect("it works");
        out.into_inner()
    }

    fn files(v: &Value, more: &[(&str, Vec<u8>)]) -> pack::Files {
        let mut all = pack::Files::from([("pet.json".into(), v.to_string().into_bytes())]);
        all.extend(more.iter().map(|(n, c)| (n.to_string(), c.clone())));
        all
    }

    fn baked(files: &pack::Files, state: State, px: u32, colors: &Value) -> (draw::Drawn, RgbaImage) {
        let pack = pack::whole(files, is_ours(files)).expect("it works");
        let drawn = draw::strip(&pack, files, state, px, &pack.colors(colors), None).expect("it works");
        let picture = image::load_from_memory(&drawn.png).expect("it works").into_rgba8();
        (drawn, picture)
    }

    #[test]
    fn every_state_of_every_character_built_in_is_drawn_and_stays_in_its_frame() {
        for id in builtin::ids() {
            let files = builtin::files(id).expect("it works");
            for state in State::ALL {
                let (drawn, all) = baked(&files, state, 96, &Value::Null);
                assert_eq!(all.dimensions(), (96 * drawn.ms.len() as u32, 96));
                for i in 0..drawn.ms.len() as u32 {
                    let row = |y: u32| (0..96).map(|x| u32::from(all.get_pixel(i * 96 + x, y).0[3])).sum::<u32>();
                    let col = |x: u32| (0..96).map(|y| u32::from(all.get_pixel(i * 96 + x, y).0[3])).sum::<u32>();
                    assert!(row(60) > 2000, "{id} {}: frame {i} is empty", state.name());
                    // Nothing solid is cut at an edge.
                    for (side, sum) in [("top", row(0)), ("left", col(0)), ("right", col(95))] {
                        assert!(sum < 400, "{id} {}: frame {i} is cut at the {side} ({sum})", state.name());
                    }
                }
            }
        }
    }

    #[test]
    fn a_chosen_colour_is_in_the_picture_and_the_old_one_is_not() {
        let mut v = small("dot");
        v["palette"] = json!([{"id": "skin", "color": "#b3202a"}]);
        v["looks"] = json!([{"id": "blue", "colors": {"skin": "#0000ff"}}]);
        let files = files(&v, &[("idle.svg", IDLE.into())]);
        let at = |colors: Value| baked(&files, State::Idle, 64, &colors).1.get_pixel(32, 32).0;
        assert_eq!(at(Value::Null), [0xb3, 0x20, 0x2a, 255]);
        assert_eq!(at(json!({"look": "blue"})), [0, 0, 255, 255]);
        // One set by itself is over the look's; what is no colour is passed over.
        assert_eq!(at(json!({"look": "blue", "skin": "#00ff00"})), [0, 255, 0, 255]);
        assert_eq!(at(json!({"look": "gone", "skin": "url(#x)"})), [0xb3, 0x20, 0x2a, 255]);
    }

    #[test]
    fn frames_that_are_pngs_webps_and_cells_of_a_sheet_are_drawn() {
        let red = RgbaImage::from_pixel(32, 32, Rgba([255, 0, 0, 255]));
        let blue = RgbaImage::from_pixel(32, 32, Rgba([0, 0, 255, 255]));
        let mut v = small("dot");
        v["states"]["idle"]["frames"] = json!(["a.png", "b.webp"]);
        let two = files(&v, &[("a.png", bytes(&red, ImageFormat::Png)), ("b.webp", bytes(&blue, ImageFormat::WebP))]);
        let (_, all) = baked(&two, State::Idle, 64, &Value::Null);
        assert_eq!((all.get_pixel(32, 32).0, all.get_pixel(96, 32).0), ([255, 0, 0, 255], [0, 0, 255, 255]));

        let mut sheet = RgbaImage::new(64, 32);
        image::imageops::replace(&mut sheet, &red, 0, 0);
        image::imageops::replace(&mut sheet, &blue, 32, 0);
        v["sheet"] = json!({"file": "s.png", "columns": 2, "rows": 1, "cell": [32, 32]});
        v["states"]["idle"]["frames"] = json!([1, 0]);
        let one = files(&v, &[("s.png", bytes(&sheet, ImageFormat::Png))]);
        let (_, all) = baked(&one, State::Idle, 64, &Value::Null);
        assert_eq!((all.get_pixel(32, 32).0, all.get_pixel(96, 32).0), ([0, 0, 255, 255], [255, 0, 0, 255]));
        // A sheet smaller than its cells need.
        v["sheet"]["rows"] = json!(2);
        let less = files(&v, &[("s.png", bytes(&sheet, ImageFormat::Png))]);
        assert!(checked(&less).expect_err("it is refused")[0].why.contains("too small"));
    }

    #[test]
    fn a_picture_too_large_or_broken_or_empty_is_a_fault_and_no_crash() {
        let mut v = small("dot");
        v["states"]["idle"]["frames"] = json!(["a.png"]);
        let why = |png: Vec<u8>| checked(&files(&v, &[("a.png", png)])).expect_err("it is refused")[0].why.clone();
        // A head that says thirty thousand pixels on a side, with nothing behind it.
        let mut wide = bytes(&RgbaImage::new(1, 1), ImageFormat::Png);
        wide[16..20].copy_from_slice(&30_000u32.to_be_bytes());
        wide[20..24].copy_from_slice(&30_000u32.to_be_bytes());
        for png in [wide, b"\x89PNG\r\n\x1a\n".to_vec(), b"nothing".to_vec()] {
            assert!(!why(png).is_empty());
        }
        assert!(why(bytes(&RgbaImage::new(9, 9), ImageFormat::Png)).contains("draws nothing"));
    }

    #[test]
    fn a_large_strip_of_many_frames_has_half_of_them_for_twice_as_long() {
        let files = builtin::files("anar").expect("it works");
        let mut v: Value = serde_json::from_slice(&files["pet.json"]).expect("it works");
        v["id"] = json!("dot");
        v["publisher"] = Value::Null;
        let frame = v["states"]["idle"]["frames"][0].clone();
        v["states"] = json!({"idle": {"frames": vec![frame.clone(); 40], "ms": 150, "still": 39}});
        let name = frame.as_str().expect("it works");
        let one = self::files(&v, &[(name, files[name].clone())]);
        let (large, _) = baked(&one, State::Idle, 384, &Value::Null);
        assert_eq!((large.ms.len(), large.ms[0], large.still), (10, 600, 9));
        let (usual, _) = baked(&one, State::Idle, 192, &Value::Null);
        assert_eq!((usual.ms.len(), usual.ms[0], usual.still), (40, 150, 39));
    }

    #[test]
    fn a_wide_canvas_makes_no_strip_larger_than_a_square_one_may_be() {
        let wide = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 32"><rect width="512" height="32" fill="#b3202a"/></svg>"##;
        let v = json!({"format": 1, "id": "dot", "version": "1.0.0", "name": "Dot",
            "canvas": {"width": 512, "height": 32},
            "states": {"idle": {"frames": vec!["idle.svg"; 64], "ms": 100, "still": 63}}});
        let one = self::files(&v, &[("idle.svg", wide.as_bytes().to_vec())]);
        // 64 frames of 3072 by 192 would be 150 MB of pixels in every face that shows them.
        let (large, picture) = baked(&one, State::Idle, 192, &Value::Null);
        assert_eq!((large.cell, large.ms.len(), large.ms[0], large.still), ((3072, 192), 4, 1600, 3));
        assert!(u64::from(picture.width()) * u64::from(picture.height()) <= 64 * 256 * 256);
        // As tall as one may be asked for, a frame alone is as much as is taken: it stands.
        let (tall, _) = baked(&one, State::Idle, 512, &Value::Null);
        assert_eq!((tall.cell, tall.ms.len(), tall.still), ((8192, 512), 1, 0));
    }
}
