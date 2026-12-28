//! Train dictionaries, and use them in both directions. The reference was given
//! dictionaries like these by hand, and read what was compressed with them.
use bu_zstd::{decode_with, encode_with, train, Dictionary, Limits, Settings, Training};

/// Small records that are alike.
fn records(count: usize) -> Vec<Vec<u8>> {
    let mut n = 1u32;
    (0..count)
        .map(|i| {
            n = n.wrapping_mul(1103515245).wrapping_add(12345);
            format!(
                "{{\"id\":{},\"name\":\"user{i}\",\"mail\":\"user{i}@example.com\",\"roles\":[\"reader\",\"writer\"],\"active\":true}}",
                n >> 9
            )
            .into_bytes()
        })
        .collect()
}

fn made(samples: &[Vec<u8>], t: &Training) -> Vec<u8> {
    let samples: Vec<&[u8]> = samples.iter().map(|s| &s[..]).collect();
    train(&samples, t).unwrap().unwrap().data
}

/// The size of `data` with the dictionary, after a round trip.
fn packed(data: &[u8], dictionary: Option<&Dictionary>) -> usize {
    let mut frame = Vec::new();
    let settings = Settings {
        dictionary,
        ..Settings::new(3, Some(data.len() as u64))
    };
    encode_with(data, &mut frame, &settings).unwrap();
    let limits = Limits {
        window: 1 << 27,
        dictionary,
        ..Limits::default()
    };
    let mut back = Vec::new();
    decode_with(&frame[..], &mut back, &limits).unwrap();
    assert_eq!(back, data);
    frame.len()
}

#[test]
fn a_dictionary_shrinks_records_that_it_has_not_seen() {
    let all = records(400);
    let (samples, rest) = all.split_at(300);
    let cover = Training {
        d: None,
        k: Some(64),
        split: 100,
        ..Training::default()
    };
    let shrink = Training {
        shrink: Some(5),
        ..Training::default()
    };
    for t in [Training::default(), cover, shrink] {
        let dictionary = Dictionary::new(made(samples, &t)).unwrap();
        let sum = |d| rest.iter().map(|r| packed(r, d)).sum::<usize>();
        let (with, without) = (sum(Some(&dictionary)), sum(None));
        assert!(with * 3 < without * 2, "{with} of {without}");
    }
}

#[test]
fn size_and_id_are_kept() {
    for size in [256, 300, 1024, 5000] {
        let t = Training {
            size,
            id: Some(77),
            ..Training::default()
        };
        let data = made(&records(200), &t);
        assert!(data.len() <= size, "{} of {size}", data.len());
        assert_eq!(Dictionary::new(data).unwrap().id, 77);
    }
}

#[test]
fn odd_samples_still_give_a_dictionary() {
    let noise = |n: usize| {
        let mut x = n as u64 + 1;
        (0..n * 37).map(move |_| {
            x = x.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
            (x >> 56) as u8
        })
    };
    let sets: [Vec<Vec<u8>>; 6] = [
        vec![b"x".to_vec(); 5],
        vec![vec![0; 5000]; 8],
        (0..40).map(|n| noise(n).collect()).collect(),
        (0..9).map(|n| vec![n; 131_072]).collect(),
        // Longer than a block, with nothing in common, and with a lot.
        (0..5).map(|n| noise(8000 + n).collect()).collect(),
        (0..5).map(|n| records(3000 + n).concat()).collect(),
    ];
    for samples in sets {
        for size in [256, 112_640] {
            let t = Training {
                size,
                ..Training::default()
            };
            let dictionary = Dictionary::new(made(&samples, &t)).unwrap();
            assert!(dictionary.id >= 32768);
            samples.iter().for_each(|s| {
                packed(s, Some(&dictionary));
            });
        }
    }
}
