use plato_tile_current::*;

fn tile(content: &str, tier: DeployTier) -> TransportTile {
    TransportTile {
        id: "a".into(),
        content: content.into(),
        source: "s".into(),
        weight: 0.5,
        tier,
        created_at: 7,
    }
}

#[test]
fn any_text_round_trips_and_keeps_its_tier() {
    for text in [
        "line1\nline2",
        "x\ts\t9\t0",
        "a\r\n",
        "back\\slash\\n",
        "\\",
        "",
    ] {
        let mut a = CurrentAdapter::new();
        a.store(tile(text, DeployTier::HumanGated));
        let mut b = CurrentAdapter::new();
        let result = b.import_tiles(&a.export_all().payload);
        assert!(result.rejected.is_empty(), "{text:?}");
        let got = b.get("a").unwrap();
        assert_eq!(got.content, text);
        assert_eq!((got.tier, got.weight), (DeployTier::HumanGated, 0.5));
    }
}

#[test]
fn damaged_lines_are_rejected() {
    for line in [
        "TILE\ta\tx\ts\t9\t0\ts\t0.5\t2\t7",
        "TILE\ta\tx\ts\theavy\t0\t7",
        "TILE\ta\tx\ts\tnan\t0\t7",
        "TILE\ta\tx\ts\t0.5\t9\t7",
        "TILE\ta\tx\ts\t0.5\t0\tsoon",
        "PLATO_CURRENT|2|2\nTILE\ta\tx\ts\t0.5\t0\t7",
    ] {
        let result = CurrentAdapter::new().import_tiles(line.as_bytes());
        assert_eq!(result.rejected.len(), 1, "{line:?}");
    }
}

#[test]
fn import_cannot_loosen_the_tier_of_a_stored_tile() {
    let mut a = CurrentAdapter::new();
    a.store(tile("kept", DeployTier::HumanGated));
    let result = a.import_tiles(b"TILE\ta\tnew\ts\t0.5\t0\t7");
    assert_eq!(result.rejected.len(), 1);
    assert_eq!(a.get("a").unwrap().content, "kept");
}

#[test]
fn exports_are_counted_and_kept_within_capacity() {
    let mut a = CurrentAdapter::new();
    a.store(tile("x", DeployTier::Live));
    a.export_tiles(&["a"]);
    assert_eq!(a.stats().exported_count, 1);
    let small = a.with_max_transport(30);
    let out = small.export_tiles(&["a"]);
    assert_eq!((out.tiles_exported, out.missing_ids.len()), (0, 1));
    assert!(out.payload.len() <= 30);
}
