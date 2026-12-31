//! Lookup of the exported names.
#[test]
fn imports_resolve() {
    for name in [
        "pthread_mutex_lock", "pthread_rwlock_rdlock", "sem_timedwait", "pthread_attr_init",
        "__cxa_atexit", "sysconf", "__stack_chk_guard", "environ",
    ] {
        assert!(compat::resolve(name).is_some(), "{name}");
    }
    assert!(compat::resolve("glClear").is_none());
}

#[test]
fn paths_are_normalized() {
    let n = |p: &str| String::from_utf8(compat::path::normalize(p.as_bytes())).unwrap();
    assert_eq!(n("/a/content/../ExtraContent//x/./y"), "/a/ExtraContent/x/y");
    assert_eq!(n("/.."), "/");
    assert_eq!(n("../a/b/.."), "../a");
}

/// Random writes, truncations and copies, checked against a plain `Vec`.
#[test]
fn copy_on_write_contents_match_a_vec() {
    use compat::cow::Contents;
    let mut seed = 1u64;
    let mut random = |below: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % below
    };
    let joined = |c: &Contents| c.pieces().flatten().copied().collect::<Vec<u8>>();
    let (mut file, mut model) = (Contents::new(), Vec::new());
    let mut copies = Vec::new();
    for step in 0..2000 {
        let at = random(100_000);
        match random(10) {
            0 => {
                file.resize(at);
                model.resize(at, 0);
            }
            1 => copies.push((file.clone(), model.clone())),
            2 => {
                let mut out = vec![0; random(50_000)];
                let n = file.read_at(at, &mut out);
                let start = at.min(model.len());
                assert_eq!(out[..n], model[start..(at + out.len()).min(model.len()).max(start)]);
            }
            _ => {
                let data = vec![step as u8; random(40_000)];
                file.write_at(at, &data);
                if !data.is_empty() {
                    model.resize(model.len().max(at + data.len()), 0);
                    model[at..at + data.len()].copy_from_slice(&data);
                }
            }
        }
        assert_eq!(file.len(), model.len());
        copies.drain(..copies.len().saturating_sub(3));
    }
    assert!(joined(&file) == model);
    assert!(copies.iter().all(|(file, model)| joined(file) == *model));
}
