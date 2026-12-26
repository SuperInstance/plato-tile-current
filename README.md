# plato-tile-current

Export and import tiles as a line protocol, to move them between ships.

## Install

```bash
cargo add plato-tile-current
```

The newest version number: see crates.io.

## Format

A header `PLATO_CURRENT2|count|count`, then one `TILE` line per tile with tab-separated id, content, source, weight, tier and creation time. Backslash, tab and line breaks in text are escaped. Payloads with the older `PLATO_CURRENT|` header are still read.

## Limits

- Check `ImportResult::rejected` after every import.
- An import cannot make a stored tile's tier less strict. For a new id, the tier is whatever the sender wrote: payloads are not signed.
- An export is at most `transport_capacity` bytes (1 MB by default). Tiles that do not fit are listed in `missing_ids`.

## Version history

See [CHANGELOG.md](CHANGELOG.md).

## License

MIT
