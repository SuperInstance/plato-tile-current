# Changelog

## 0.2.0

- New wire format with escaping: line breaks and tabs in a tile now survive, and text can no longer set the tier or weight. 0.1 cannot read it. 0.1 payloads are still read.
- Damaged lines are rejected: extra fields, bad weight, unknown tier, bad time, or fewer tiles than the header says.
- An import cannot move a stored tile to a less strict tier.
- Exports respect `transport_capacity` and are counted in `exported_count`.
