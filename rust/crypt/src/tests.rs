use std::io::Cursor;
use std::process::Command;

use super::*;

const SIZES: [usize; 7] = [0, 1, 17, BLOCK - 1, BLOCK, BLOCK + 1, 3 * BLOCK + 5];

fn some(n: usize) -> Vec<u8> {
    let mut x = 1u64;
    (0..n)
        .map(|_| {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (x >> 33) as u8
        })
        .collect()
}

fn sealed(data: &[u8], key: &Key) -> Vec<u8> {
    let mut out = Vec::new();
    assert_eq!(seal(data, &mut out, key).unwrap(), data.len() as u64);
    out
}

fn opened(raw: &[u8], key: &Key) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    Opened::new(Cursor::new(raw), key)?.read_to_end(&mut out)?;
    Ok(out)
}

#[test]
fn what_goes_in_comes_out() {
    let key = Key::new(&[3; 32]);
    for n in SIZES {
        let data = some(n);
        let raw = sealed(&data, &key);
        assert_eq!(raw.len() as u64, sealed_len(n as u64));
        assert_eq!(contents_len(raw.len() as u64), Some(n as u64));
        assert!(is_sealed(&raw));
        assert_eq!(opened(&raw, &key).unwrap(), data, "{n} bytes");
        assert_ne!(raw, sealed(&data, &key), "never the same twice");
        if n > 0 {
            assert!(opened(&raw, &Key::new(&[4; 32])).is_err(), "another key");
        }
    }
}

#[test]
fn read_from_anywhere() {
    let key = Key::new(&[3; 32]);
    let data = some(3 * BLOCK + 5);
    let mut f = Opened::new(Cursor::new(sealed(&data, &key)), &key).unwrap();
    for at in [
        3 * BLOCK + 4,
        0,
        BLOCK - 1,
        BLOCK,
        2 * BLOCK + 9,
        3 * BLOCK + 5,
        9 * BLOCK,
    ] {
        f.seek(SeekFrom::Start(at as u64)).unwrap();
        let mut got = Vec::new();
        (&mut f).take(70_000).read_to_end(&mut got).unwrap();
        let end = data.len().min(at + 70_000);
        assert_eq!(got, data.get(at..end).unwrap_or_default(), "from {at}");
    }
    assert_eq!(f.seek(SeekFrom::End(-5)).unwrap(), f.len() - 5);
    assert!(f.seek(SeekFrom::End(-1_000_000)).is_err());
}

#[test]
fn damage_is_noticed() {
    let key = Key::new(&[3; 32]);
    let raw = sealed(&some(2 * BLOCK + 100), &key);
    // (the first bytes say what it is; from there on, any changed bit)
    for at in [8, 31, 32, 48, SEALED, SEALED + 40, raw.len() - 1] {
        let mut hurt = raw.clone();
        hurt[at] ^= 1;
        assert!(opened(&hurt, &key).is_err(), "byte {at}");
    }
    assert!(opened(&raw[..raw.len() - 1], &key).is_err());
    assert!(opened(&raw[..20], &key).is_err());
    assert!(opened(b"plain words, long enough to hold a header", &key).is_err());
    // two blocks changed places
    let mut swapped = raw.clone();
    swapped[HEADER..HEADER + 2 * SEALED].rotate_left(SEALED);
    assert!(opened(&swapped, &key).is_err());
}

#[test]
fn counting_blocks_carries_over() {
    let mut first = [0u8; NONCE];
    first[0] = 0xff;
    first[1] = 0xff;
    let n = nonce_at(&first, 1);
    assert_eq!(&n.as_slice()[..4], &[0, 0, 1, 0]);
    assert!(nonce_at(&[0xff; NONCE], 1).iter().all(|b| *b == 0));
    assert_eq!(nonce_at(&[0; NONCE], u64::MAX).as_slice()[7..9], [0xff, 0]);
}

/// Each reads what the other wrote, when FUSION_TEST_RCLONE names an rclone.
#[test]
fn rclone_and_fusion_read_each_other() {
    let Some(rclone) = std::env::var_os("FUSION_TEST_RCLONE") else {
        return;
    };
    let d = std::env::temp_dir().join(format!("fusion-crypt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("locked")).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(&rclone)
            .args(args)
            .env("RCLONE_CONFIG", d.join("rclone.conf"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    std::fs::write(d.join("rclone.conf"), "").unwrap();
    let (p1, p2) = (
        run(&["obscure", "first words"]),
        run(&["obscure", "second words"]),
    );
    std::fs::write(
        d.join("rclone.conf"),
        format!(
            "[c]\ntype = crypt\nremote = {}\npassword = {p1}\npassword2 = {p2}\nfilename_encryption = off\n\
             directory_name_encryption = false\nsuffix = none\n",
            d.join("locked").display()
        ),
    )
    .unwrap();
    let key = Key::from_passwords("first words", "second words").unwrap();
    for n in SIZES {
        let data = some(n);
        let ours = std::fs::File::create(d.join("locked/ours")).unwrap();
        seal(&data[..], ours, &key).unwrap();
        run(&["copyto", "c:ours", &d.join("back").to_string_lossy()]);
        assert_eq!(
            std::fs::read(d.join("back")).unwrap(),
            data,
            "ours, {n} bytes"
        );
        std::fs::write(d.join("in"), &data).unwrap();
        run(&[
            "copyto",
            "--ignore-times",
            &d.join("in").to_string_lossy(),
            "c:theirs",
        ]);
        let raw = std::fs::read(d.join("locked/theirs")).unwrap();
        assert_eq!(opened(&raw, &key).unwrap(), data, "rclone's, {n} bytes");
    }
    let _ = std::fs::remove_dir_all(&d);
}
