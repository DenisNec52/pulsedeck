use super::*;
use std::time::Instant;

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pd-lib-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn wav(path: &Path, secs: f32) {
    let spec = hound::WavSpec { channels: 1, sample_rate: 8000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for _ in 0..(8000.0 * secs) as usize {
        w.write_sample(0i16).unwrap();
    }
    w.finalize().unwrap();
}

/// Inserisce una riga "a mano" (senza file) per i test di ricerca.
fn insert(lib: &mut Library, path: &str, title: &str, artist: &str, genre: &str) -> i64 {
    let s = search_text(title, artist, "", genre, None);
    lib.conn
        .execute(
            "INSERT INTO tracks (path,title,artist,genre,added_at,search) VALUES (?1,?2,?3,?4,?5,?6)",
            params![path, title, artist, genre, now(), s],
        )
        .unwrap();
    lib.conn.last_insert_rowid()
}

#[test]
fn migrazione_idempotente() {
    let d = tmpdir("mig");
    let p = d.join("sub").join("lib.db");
    {
        let mut l = Library::open(&p).unwrap();
        l.create_playlist("a").unwrap();
        assert_eq!(l.schema_version().unwrap(), 1);
    }
    let l = Library::open(&p).unwrap();
    assert_eq!(l.schema_version().unwrap(), 1);
    assert_eq!(l.playlists().unwrap().len(), 1);
}

#[test]
fn scan_cartella() {
    let d = tmpdir("scan");
    wav(&d.join("a.wav"), 1.0);
    std::fs::create_dir_all(d.join("sotto")).unwrap();
    wav(&d.join("sotto").join("b.WAV"), 2.5);
    wav(&d.join("c.wav"), 0.5);
    std::fs::write(d.join("note.txt"), "x").unwrap();
    std::fs::write(d.join("rotto.mp3"), b"non sono un mp3").unwrap();

    let mut l = Library::open_in_memory().unwrap();
    let cancel = AtomicBool::new(false);
    let mut calls = 0;
    let r = l.scan_folder(&d, &mut |_, _| calls += 1, &cancel).unwrap();
    assert!(calls >= 2);
    assert_eq!((r.found, r.added, r.updated, r.failed), (4, 4, 0, 1));
    assert_eq!(l.count().unwrap(), 4);
    let b = l.find_by_path(&d.join("sotto").join("b.WAV")).unwrap().unwrap();
    assert_eq!(b.title, "b");
    assert!((b.duration - 2.5).abs() < 0.05, "durata {}", b.duration);
    let a = l.find_by_path(&d.join("a.wav")).unwrap().unwrap();
    assert!((a.duration - 1.0).abs() < 0.05);
    let rotto = l.find_by_path(&d.join("rotto.mp3")).unwrap().unwrap();
    assert_eq!(rotto.title, "rotto");

    let r2 = l.scan_folder(&d, &mut |_, _| {}, &cancel).unwrap();
    assert_eq!((r2.found, r2.added, r2.updated), (4, 0, 0));
    // add_file è un upsert: stesso id
    assert_eq!(l.add_file(&d.join("a.wav")).unwrap(), a.id);
    assert_eq!(l.count().unwrap(), 4);

    // annullamento: non aggiunge nulla
    let mut l2 = Library::open_in_memory().unwrap();
    let stop = AtomicBool::new(true);
    let r3 = l2.scan_folder(&d, &mut |_, _| {}, &stop).unwrap();
    assert_eq!((r3.found, r3.added), (4, 0));
}

#[test]
fn ricerca_e_ordinamenti() {
    let mut l = Library::open_in_memory().unwrap();
    let a = insert(&mut l, "/a", "Blue Monday", "New Order", "Synth");
    let b = insert(&mut l, "/b", "alpha", "Zed", "House");
    let c = insert(&mut l, "/c", "Charlie House", "New Zed", "House");
    l.set_analysis(a, 128.4, Some("10A")).unwrap();
    l.set_analysis(b, 90.0, Some("2B")).unwrap();
    l.set_analysis(c, 128.0, None).unwrap();

    assert_eq!(l.search("", SortBy::Title, true, 10).unwrap().len(), 3);
    let ids = |q: &str| l.search(q, SortBy::Title, true, 10).unwrap().iter().map(|t| t.id).collect::<Vec<_>>();
    assert_eq!(ids("house"), vec![b, c]);
    assert_eq!(ids("HOUSE zed"), vec![b, c]);
    assert_eq!(ids("house new"), vec![c]);
    assert_eq!(ids("128"), vec![a, c]);
    assert_eq!(ids("10a"), vec![a]);
    assert!(ids("nulla").is_empty());
    assert_eq!(ids("it's \"%"), Vec::<i64>::new());

    let by = |s, asc| l.search("", s, asc, 10).unwrap().iter().map(|t| t.id).collect::<Vec<_>>();
    assert_eq!(by(SortBy::Title, true), vec![b, a, c]);
    assert_eq!(by(SortBy::Title, false), vec![c, a, b]);
    assert_eq!(by(SortBy::Bpm, true), vec![b, c, a]);
    assert_eq!(by(SortBy::Key, true), vec![b, a, c]); // 2B, 10A, senza key in fondo
    assert_eq!(by(SortBy::Artist, true), vec![a, c, b]);
    assert_eq!(l.search("", SortBy::Added, true, 2).unwrap().len(), 2);
}

#[test]
fn analisi_e_non_analizzati() {
    let mut l = Library::open_in_memory().unwrap();
    let a = insert(&mut l, "/a", "a", "", "");
    let b = insert(&mut l, "/b", "b", "", "");
    assert_eq!(l.unanalyzed(10).unwrap().len(), 2);
    l.set_analysis(a, 120.0, Some("8A")).unwrap();
    let u = l.unanalyzed(10).unwrap();
    assert_eq!(u.len(), 1);
    assert_eq!(u[0].id, b);
    let t = l.get(a).unwrap().unwrap();
    assert!(t.analyzed && t.bpm == 120.0 && t.key.as_deref() == Some("8A"));
    assert!(l.set_analysis(999, 1.0, None).is_err());
}

#[test]
fn playlist() {
    let mut l = Library::open_in_memory().unwrap();
    let t: Vec<i64> = (0..3).map(|i| insert(&mut l, &format!("/{i}"), &format!("t{i}"), "", "")).collect();
    let p = l.create_playlist("Zeta").unwrap();
    let q = l.create_playlist("alfa").unwrap();
    l.add_to_playlist(p, t[0]).unwrap();
    l.add_to_playlist(p, t[1]).unwrap();
    l.add_to_playlist(p, t[2]).unwrap();
    l.add_to_playlist(p, t[0]).unwrap(); // duplicato ammesso
    let titles = |l: &Library| l.playlist_tracks(p).unwrap().iter().map(|x| x.title.clone()).collect::<Vec<_>>();
    assert_eq!(titles(&l), ["t0", "t1", "t2", "t0"]);
    l.move_in_playlist(p, 0, 2).unwrap();
    assert_eq!(titles(&l), ["t1", "t2", "t0", "t0"]);
    l.remove_from_playlist(p, 1).unwrap();
    assert_eq!(titles(&l), ["t1", "t0", "t0"]);
    l.add_to_playlist(p, t[2]).unwrap();
    assert_eq!(titles(&l), ["t1", "t0", "t0", "t2"]);
    assert!(l.move_in_playlist(p, 9, 0).is_err());
    l.rename_playlist(q, "Beta").unwrap();
    let pl = l.playlists().unwrap();
    assert_eq!(pl, vec![(q, "Beta".to_string(), 0), (p, "Zeta".to_string(), 4)]);
    // cascata: via la playlist spariscono le righe, via un brano sparisce dalle playlist
    l.remove_track(t[0]).unwrap();
    assert_eq!(titles(&l), ["t1", "t2"]);
    l.delete_playlist(p).unwrap();
    let n: i64 = l.conn.query_row("SELECT COUNT(*) FROM playlist_items", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
    assert_eq!(l.count().unwrap(), 2);
}

#[test]
fn cronologia() {
    let mut l = Library::open_in_memory().unwrap();
    let a = insert(&mut l, "/a", "a", "", "");
    let b = insert(&mut l, "/b", "b", "", "");
    l.mark_played(a).unwrap();
    l.mark_played(b).unwrap();
    l.mark_played(a).unwrap();
    let h = l.history(10).unwrap();
    assert_eq!(h.iter().map(|(t, _)| t.id).collect::<Vec<_>>(), vec![a, b, a]);
    assert_eq!(h[0].0.play_count, 2);
    assert!(h[0].0.last_played.is_some());
    assert_eq!(l.get(b).unwrap().unwrap().play_count, 1);
    assert_eq!(l.history(2).unwrap().len(), 2);
}

#[test]
fn rimozione_mancanti() {
    let d = tmpdir("miss");
    wav(&d.join("x.wav"), 0.2);
    wav(&d.join("y.wav"), 0.2);
    let mut l = Library::open_in_memory().unwrap();
    l.scan_folder(&d, &mut |_, _| {}, &AtomicBool::new(false)).unwrap();
    std::fs::remove_file(d.join("y.wav")).unwrap();
    assert_eq!(l.remove_missing().unwrap(), 1);
    assert_eq!(l.count().unwrap(), 1);
}

#[test]
fn ricerca_10000_righe() {
    let mut l = Library::open_in_memory().unwrap();
    {
        let tx = l.conn.transaction().unwrap();
        for i in 0..10_000 {
            let s = search_text(&format!("Brano {i}"), &format!("Artista {}", i % 50), "", "House", None);
            tx.execute(
                "INSERT INTO tracks (path,title,artist,bpm,added_at,search) VALUES (?1,?2,?3,?4,?5,?6)",
                params![format!("/p/{i}"), format!("Brano {i}"), format!("Artista {}", i % 50), 90.0 + (i % 60) as f64, i, s],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let t = Instant::now();
    let r = l.search("artista 7 house 128", SortBy::Title, true, 200).unwrap();
    let ms = t.elapsed().as_millis();
    assert!(!r.is_empty());
    assert!(ms < 50, "ricerca troppo lenta: {ms} ms");
    let t = Instant::now();
    let r = l.search("", SortBy::Bpm, false, 200).unwrap();
    assert_eq!(r.len(), 200);
    assert!(t.elapsed().as_millis() < 50);
}
