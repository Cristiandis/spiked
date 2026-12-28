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
