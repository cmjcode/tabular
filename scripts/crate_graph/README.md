# crate_graph

Pengukuran graf modul untuk pemisahan workspace (lihat ADR multi-crate).

```bash
python3 scripts/crate_graph/graph.py . /tmp/graph.json   # ukuran, pemakaian egui, rujukan crate::X
python3 scripts/crate_graph/layers.py /tmp/graph.json     # rujukan headless -> GUI, siklus
```

Rujukan dihitung dengan regex `crate::<modul>`, jadi import bergrup (`use crate::{a, b}`)
tidak terhitung. Angkanya batas bawah; daftar pasti datang dari compiler.
