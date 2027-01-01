<div align="center">

# QoL Frecency

Frequency and recency ranking for qol-tools plugins.

</div>

## Quick start

```toml
[dependencies]
qol-frecency.workspace = true
```

```rust
use qol_frecency::default_store_path;
use qol_frecency::ranking::{RankKey, Ranking};

let usage = default_store_path("my-plugin");
let raises = usage.with_file_name("my-plugin-raises.toml");
let mut ranking = Ranking::load(usage, raises);

let placed = ranking.searched("fire", found_rows);
ranking.record(RankKey::of(&entry));
```

## About

Places every row of a list by how well it matches, how often and how recently it was used, and how far the user raised it. Old use fades out by exponential decay. A list's rows implement `Ranked`, so no kind of row is left out.

## License

PolyForm Noncommercial 1.0.0
