//! Replays every kept clip through the decoders and compares what they read
//! with the clip's `.expected` file. `BLESS=1` writes the files instead.

use eq_network_replay::{clip::Clip, clip_files, clips_folder, decode, scrub};

#[test]
fn every_clip_reads_as_expected() {
    let bless = std::env::var_os("BLESS").is_some();
    let clips = clip_files(&clips_folder()).expect("clips folder");
    assert!(
        !clips.is_empty(),
        "no clips under {}",
        clips_folder().display()
    );
    let mut changed = Vec::new();
    for path in clips {
        let text = std::fs::read_to_string(&path).expect("clip");
        let clip = Clip::parse(&text).unwrap_or_else(|e| panic!("{}: {e:#}", path.display()));
        assert_eq!(
            Clip::parse(&clip.to_text()).expect("round trip"),
            clip,
            "{} does not round-trip",
            path.display()
        );
        scrub::scrub(&mut clip.clone(), &[])
            .unwrap_or_else(|e| panic!("{} can't be scrubbed: {e:#}", path.display()));
        let read = decode::replay(&clip);
        let expected_path = path.with_extension("expected");
        if bless {
            std::fs::write(&expected_path, &read).expect("write expected");
            continue;
        }
        let expected = std::fs::read_to_string(&expected_path).unwrap_or_else(|e| {
            panic!(
                "{}: {e}. For a new clip, BLESS=1 writes it.",
                expected_path.display()
            )
        });
        if expected.replace("\r\n", "\n") != read {
            let first = expected
                .lines()
                .zip(read.lines())
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| expected.lines().count().min(read.lines().count()));
            changed.push(format!(
                "{} (line {}):\n  expected: {}\n  now read: {}",
                clip.label,
                first + 1,
                expected.lines().nth(first).unwrap_or("(end)"),
                read.lines().nth(first).unwrap_or("(end)"),
            ));
        }
    }
    assert!(
        changed.is_empty(),
        "the decoders now read these clips differently. If the change is \
         intended, run `BLESS=1 cargo test -p eq-network-replay` and review \
         the .expected diff.\n{}",
        changed.join("\n")
    );
}
