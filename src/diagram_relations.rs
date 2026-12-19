//! Relasi "virtual" antar tabel yang tidak punya foreign key di database.
//!
//! Banyak database (terutama MySQL lama / MyISAM) tidak mendeklarasikan FK,
//! padahal relasinya jelas dari nama kolom: `orders.customer_id` ->
//! `customers.id`, `kandang.id_user` -> `user.id_user`. Modul ini menyarankan
//! relasi tersebut dari kemiripan nama (plus kecocokan tipe bila diketahui).
//! Relasi yang diterima disimpan di `DiagramState::virtual_relations`, terpisah
//! dari FK database, sehingga tidak tertimpa saat skema di-refresh.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use crate::models::structs::{
    DiagramNode, DiagramState, LinkedDatabase, RelationOrigin, VirtualRelation,
};

#[derive(Clone, Debug, PartialEq)]
pub struct RelationSuggestion {
    pub relation: VirtualRelation,
    /// 0.0..=1.0; makin tinggi makin yakin.
    pub score: f32,
    /// Alasan singkat untuk ditampilkan ke user.
    pub reason: String,
}

/// Saran relasi untuk kolom yang belum punya FK maupun relasi virtual.
/// Menggabungkan pencarian berbasis FK pattern (seperti `customer_id` -> `customers.id`)
/// dan kemiripan nama kolom non-generik (seperti `imei`, `sku`, `uuid`) di seluruh diagram.
pub fn suggest_relations(state: &DiagramState) -> Vec<RelationSuggestion> {
    suggest_relations_data(
        &state.nodes,
        &state.virtual_relations,
        &AtomicBool::new(false),
    )
    .unwrap_or_default()
}

/// Versi headless dari [`suggest_relations`]; `None` bila dibatalkan lewat `cancel`.
///
/// Diagram besar (ratusan tabel) punya puluhan ribu kolom, jadi membandingkan
/// setiap kolom dengan setiap kolom lain tidak layak. Kemiripan hanya bergantung
/// pada nama kolom, sehingga yang dibandingkan adalah nama *unik*; hasilnya lalu
/// dijabarkan ke semua tabel yang memiliki nama tersebut.
pub fn suggest_relations_data(
    nodes: &[DiagramNode],
    virtual_relations: &[VirtualRelation],
    cancel: &AtomicBool,
) -> Option<Vec<RelationSuggestion>> {
    let tables: Vec<TableInfo> = nodes.iter().map(TableInfo::new).collect();
    let mut out: Vec<RelationSuggestion> = Vec::new();

    // Indeks agar kandidat parent tidak dicari dengan memindai semua tabel.
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut by_sole_pk: HashMap<String, Vec<usize>> = HashMap::new();
    let mut first_by_id: HashMap<&str, usize> = HashMap::new();
    for (i, t) in tables.iter().enumerate() {
        for name in &t.names {
            by_name.entry(name.as_str()).or_default().push(i);
        }
        if let [pk] = t.pks.as_slice() {
            by_sole_pk
                .entry(pk.to_ascii_lowercase())
                .or_default()
                .push(i);
        }
        first_by_id.entry(t.node.id.as_str()).or_insert(i);
    }
    let linked_columns: HashSet<(&str, &str)> = virtual_relations
        .iter()
        .map(|r| (r.child.as_str(), r.child_column.as_str()))
        .collect();
    let linked_pairs: HashSet<(&str, &str, &str, &str)> = virtual_relations
        .iter()
        .map(|r| {
            (
                r.child.as_str(),
                r.child_column.as_str(),
                r.parent.as_str(),
                r.parent_column.as_str(),
            )
        })
        .collect();

    // 1. Relasi berbasis Foreign Key pattern (misal `customer_id` -> `customers.id`)
    let mut candidates: Vec<usize> = Vec::new();
    for child in &tables {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        for column in &child.node.columns {
            if child.node.is_fk_column(column)
                || linked_columns.contains(&(child.node.id.as_str(), column.as_str()))
            {
                continue;
            }
            let lower = column.to_lowercase();
            // Hanya tabel yang namanya cocok dengan stem kolom, atau yang PK
            // tunggalnya bernama sama, yang bisa lolos `match_parent`.
            candidates.clear();
            if let Some(stem) = fk_stem(&lower) {
                for key in [stem.to_string(), singular(stem)] {
                    if let Some(found) = by_name.get(key.as_str()) {
                        candidates.extend_from_slice(found);
                    }
                }
            }
            if let Some(found) = by_sole_pk.get(&column.to_ascii_lowercase()) {
                candidates.extend_from_slice(found);
            }
            candidates.sort_unstable();
            candidates.dedup();

            let mut best: Option<RelationSuggestion> = None;
            for parent in candidates
                .iter()
                .map(|&i| &tables[i])
                .filter(|t| t.node.id != child.node.id)
            {
                let Some((target, score, reason)) = match_parent(&lower, column, child, parent)
                else {
                    continue;
                };
                if !types_compatible(child.type_of(column), parent.type_of(&target)) {
                    continue;
                }
                if best.as_ref().is_none_or(|b| score > b.score) {
                    best = Some(RelationSuggestion {
                        relation: VirtualRelation {
                            child: child.node.id.clone(),
                            child_column: column.clone(),
                            parent: parent.node.id.clone(),
                            parent_column: target,
                            origin: RelationOrigin::Inferred,
                        },
                        score,
                        reason,
                    });
                }
            }
            out.extend(best);
        }
    }

    // 2. Relasi berbasis kemiripan nama kolom non-generik antar pasangan tabel (misal `imei`, `sku`, dsb.)
    //
    // Kumpulkan nama kolom unik beserta lokasinya (tabel, indeks kolom). Kolom generik
    // dan kolom foreign key (`_id` / `id_`, ditangani Section 1) tidak ikut.
    let mut name_ids: HashMap<&str, usize> = HashMap::new();
    let mut features: Vec<ColumnFeatures> = Vec::new();
    let mut occurrences: Vec<Vec<(usize, usize)>> = Vec::new();
    let mut families: Vec<Vec<Option<String>>> = Vec::with_capacity(tables.len());
    let mut pk_flags: Vec<Vec<bool>> = Vec::with_capacity(tables.len());
    for (ti, t) in tables.iter().enumerate() {
        families.push(
            t.node
                .columns
                .iter()
                .map(|c| t.type_of(c).map(type_family))
                .collect(),
        );
        pk_flags.push(
            t.node
                .columns
                .iter()
                .map(|c| t.pks.iter().any(|pk| pk.eq_ignore_ascii_case(c)))
                .collect(),
        );
        for (ci, c) in t.node.columns.iter().enumerate() {
            if is_generic_column_name(c) || c.ends_with("_id") || c.starts_with("id_") {
                continue;
            }
            let id = *name_ids.entry(c.as_str()).or_insert_with(|| {
                features.push(ColumnFeatures::new(c));
                occurrences.push(Vec::new());
                features.len() - 1
            });
            occurrences[id].push((ti, ci));
        }
    }

    for a in 0..features.len() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        for b in a..features.len() {
            let Some(sim_ab) = similarity(&features[a], &features[b]) else {
                continue;
            };
            // Skornya simetris, tapi teks alasannya mengikuti urutan argumen.
            let sim_ba = if a == b {
                None
            } else {
                similarity(&features[b], &features[a])
            };
            for &(ta, ca) in &occurrences[a] {
                for &(tb, cb) in &occurrences[b] {
                    if ta == tb || (a == b && ta > tb) {
                        continue;
                    }
                    // Tabel dengan indeks lebih kecil selalu menjadi sisi pertama.
                    let (i1, x1, i2, x2, sim) = if ta < tb {
                        (ta, ca, tb, cb, &sim_ab)
                    } else {
                        (tb, cb, ta, ca, sim_ba.as_ref().unwrap_or(&sim_ab))
                    };
                    let (t1, t2) = (&tables[i1], &tables[i2]);
                    if t1.node.id == t2.node.id {
                        continue;
                    }
                    // Di suggest_relations global, tipe data harus kompatibel
                    if let (Some(f1), Some(f2)) = (&families[i1][x1], &families[i2][x2])
                        && f1 != f2
                    {
                        continue;
                    }
                    let t1_is_pk = pk_flags[i1][x1];
                    let t2_is_pk = pk_flags[i2][x2];

                    // Jika keduanya adalah sole primary key, arahnya ambigu (1:1)
                    if t1.pks.len() == 1 && t2.pks.len() == 1 && t1_is_pk && t2_is_pk {
                        continue;
                    }
                    let c1 = &t1.node.columns[x1];
                    let c2 = &t2.node.columns[x2];
                    let (sim_score, sim_reason) = sim;

                    let (child, child_col, parent, parent_col, reason, final_score) =
                        if t2_is_pk && !t1_is_pk {
                            (
                                t1,
                                c1,
                                t2,
                                c2,
                                format!("`{c2}` is primary key of `{}`", t2.node.id),
                                (sim_score + 0.05).min(1.0),
                            )
                        } else if t1_is_pk && !t2_is_pk {
                            (
                                t2,
                                c2,
                                t1,
                                c1,
                                format!("`{c1}` is primary key of `{}`", t1.node.id),
                                (sim_score + 0.05).min(1.0),
                            )
                        } else {
                            (
                                t1,
                                c1,
                                t2,
                                c2,
                                format!("{sim_reason} in `{}`", t2.node.id),
                                *sim_score,
                            )
                        };
                    let (child_id, parent_id) = (child.node.id.as_str(), parent.node.id.as_str());

                    // Sudah ada sebagai relasi virtual atau FK database (kedua arah)?
                    let declared = |from: &str, from_col: &str, to: &str, to_col: &str| {
                        first_by_id.get(from).is_some_and(|&i| {
                            tables[i].node.foreign_keys.iter().any(|fk| {
                                fk.column_name.eq_ignore_ascii_case(from_col)
                                    && fk.referenced_table_name.eq_ignore_ascii_case(to)
                                    && fk.referenced_column_name.eq_ignore_ascii_case(to_col)
                            })
                        })
                    };
                    if linked_pairs.contains(&(child_id, child_col, parent_id, parent_col))
                        || linked_pairs.contains(&(parent_id, parent_col, child_id, child_col))
                        || declared(child_id, child_col, parent_id, parent_col)
                        || declared(parent_id, parent_col, child_id, child_col)
                    {
                        continue;
                    }
                    out.push(RelationSuggestion {
                        relation: VirtualRelation {
                            child: child_id.to_string(),
                            child_column: child_col.clone(),
                            parent: parent_id.to_string(),
                            parent_column: parent_col.clone(),
                            origin: RelationOrigin::Inferred,
                        },
                        score: final_score,
                        reason,
                    });
                }
            }
        }
    }

    // Deduplikasi di kedua arah relasi (yang pertama muncul dipertahankan)
    let keep: Vec<bool> = {
        let mut seen: HashSet<(&str, &str, &str, &str)> = HashSet::with_capacity(out.len());
        out.iter()
            .map(|s| {
                let r = &s.relation;
                let key = (
                    r.child.as_str(),
                    r.child_column.as_str(),
                    r.parent.as_str(),
                    r.parent_column.as_str(),
                );
                let reversed = (key.2, key.3, key.0, key.1);
                !seen.contains(&reversed) && seen.insert(key)
            })
            .collect()
    };
    let mut keep = keep.into_iter();
    out.retain(|_| keep.next().unwrap_or(false));

    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.relation.child.cmp(&b.relation.child))
            .then_with(|| a.relation.child_column.cmp(&b.relation.child_column))
            .then_with(|| a.relation.parent.cmp(&b.relation.parent))
            .then_with(|| a.relation.parent_column.cmp(&b.relation.parent_column))
    });
    Some(out)
}

/// Pencarian "Suggest from all similar columns" yang berjalan di thread terpisah
/// agar UI tidak membeku pada diagram besar.
#[derive(Clone, Debug)]
pub struct RelationSuggestJob {
    receiver: Arc<Mutex<mpsc::Receiver<Vec<RelationSuggestion>>>>,
    cancel: Arc<AtomicBool>,
}

impl RelationSuggestJob {
    /// `on_done` dipanggil dari thread pekerja setelah hasil dikirim (mis. untuk
    /// meminta repaint).
    pub fn spawn(
        nodes: Vec<DiagramNode>,
        virtual_relations: Vec<VirtualRelation>,
        on_done: impl FnOnce() + Send + 'static,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let spawned = std::thread::Builder::new()
            .name("relation-suggest".to_string())
            .spawn(move || {
                if let Some(found) =
                    suggest_relations_data(&nodes, &virtual_relations, &worker_cancel)
                {
                    let _ = sender.send(found);
                }
                on_done();
            });
        if let Err(e) = spawned {
            // Sender ikut ter-drop, sehingga `poll` langsung melaporkan hasil kosong.
            log::warn!("[DIAGRAM] failed to start relation suggestion thread: {e}");
        }
        Self {
            receiver: Arc::new(Mutex::new(receiver)),
            cancel,
        }
    }

    /// `Some` bila pekerjaan sudah selesai (kosong bila thread gagal atau dibatalkan).
    pub fn poll(&self) -> Option<Vec<RelationSuggestion>> {
        let Ok(receiver) = self.receiver.lock() else {
            return Some(Vec::new());
        };
        match receiver.try_recv() {
            Ok(found) => Some(found),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Vec::new()),
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Tambahkan relasi virtual bila belum ada (child + kolom + parent sama).
/// Mengembalikan `false` bila duplikat atau relasi ke dirinya sendiri.
pub fn add_virtual_relation(state: &mut DiagramState, relation: VirtualRelation) -> bool {
    if relation.child == relation.parent && relation.child_column == relation.parent_column {
        return false;
    }
    let exists = state.virtual_relations.iter().any(|r| {
        r.child == relation.child
            && r.child_column == relation.child_column
            && r.parent == relation.parent
            && r.parent_column == relation.parent_column
    });
    if exists {
        return false;
    }
    state.virtual_relations.push(relation);
    true
}

/// Tambahkan banyak relasi virtual sekaligus; mengembalikan jumlah yang benar-benar
/// ditambahkan. Dipakai saat menerima ribuan saran, di mana `add_virtual_relation`
/// per item akan memindai ulang seluruh daftar setiap kali.
pub fn add_virtual_relations(
    state: &mut DiagramState,
    relations: impl IntoIterator<Item = VirtualRelation>,
) -> usize {
    type Key = (String, String, String, String);
    let key = |r: &VirtualRelation| -> Key {
        (
            r.child.clone(),
            r.child_column.clone(),
            r.parent.clone(),
            r.parent_column.clone(),
        )
    };
    let mut existing: HashSet<Key> = state.virtual_relations.iter().map(key).collect();
    let mut added = 0;
    for relation in relations {
        if relation.child == relation.parent && relation.child_column == relation.parent_column {
            continue;
        }
        if existing.insert(key(&relation)) {
            state.virtual_relations.push(relation);
            added += 1;
        }
    }
    added
}

/// Kolom-kolom umum yang tidak boleh dihubungkan otomatis hanya karena namanya sama,
/// kecuali bila salah satunya memenuhi aturan foreign key / primary key.
pub fn is_generic_column_name(col: &str) -> bool {
    let lower = col.to_lowercase();
    let clean = strip_column_affixes(&lower);
    matches!(
        lower.as_str(),
        "id" | "name"
            | "nama"
            | "title"
            | "judul"
            | "type"
            | "tipe"
            | "jenis"
            | "status"
            | "state"
            | "description"
            | "deskripsi"
            | "keterangan"
            | "desc"
            | "notes"
            | "note"
            | "catatan"
            | "remark"
            | "remarks"
            | "comment"
            | "comments"
            | "created_at"
            | "updated_at"
            | "deleted_at"
            | "created_time"
            | "updated_time"
            | "deleted_time"
            | "create_time"
            | "update_time"
            | "delete_time"
            | "timestamp"
            | "is_active"
            | "active"
            | "enabled"
            | "is_deleted"
            | "created_by"
            | "updated_by"
            | "deleted_by"
            | "value"
            | "nilai"
            | "data"
            | "code"
            | "kode"
            | "no"
            | "nomor"
            | "num"
            | "number"
            | "date"
            | "tanggal"
            | "tgl"
            | "time"
            | "waktu"
            | "jam"
            | "flag"
            | "order"
            | "seq"
            | "sequence"
            | "sort"
            | "version"
            | "extra"
    ) || matches!(
        clean,
        "id" | "name"
            | "nama"
            | "title"
            | "type"
            | "status"
            | "state"
            | "desc"
            | "note"
            | "remark"
            | "date"
            | "time"
            | "code"
            | "val"
            | "flag"
    )
}

fn is_already_related(
    nodes: &[DiagramNode],
    virtual_relations: &[VirtualRelation],
    child_table: &str,
    child_col: &str,
    parent_table: &str,
    parent_col: &str,
) -> bool {
    if child_table == parent_table && child_col == parent_col {
        return true;
    }
    // Cek relasi virtual di kedua arah
    if virtual_relations.iter().any(|r| {
        (r.child == child_table
            && r.child_column == child_col
            && r.parent == parent_table
            && r.parent_column == parent_col)
            || (r.child == parent_table
                && r.child_column == parent_col
                && r.parent == child_table
                && r.parent_column == child_col)
    }) {
        return true;
    }
    // Cek relasi foreign key fisik dari database di kedua arah
    if let Some(child_node) = nodes.iter().find(|n| n.id == child_table) {
        if child_node.foreign_keys.iter().any(|fk| {
            fk.column_name.eq_ignore_ascii_case(child_col)
                && fk.referenced_table_name.eq_ignore_ascii_case(parent_table)
                && fk.referenced_column_name.eq_ignore_ascii_case(parent_col)
        }) {
            return true;
        }
    }
    if let Some(parent_node) = nodes.iter().find(|n| n.id == parent_table) {
        if parent_node.foreign_keys.iter().any(|fk| {
            fk.column_name.eq_ignore_ascii_case(parent_col)
                && fk.referenced_table_name.eq_ignore_ascii_case(child_table)
                && fk.referenced_column_name.eq_ignore_ascii_case(child_col)
        }) {
            return true;
        }
    }
    false
}

/// Jarak edit tepat 1 (satu substitusi, sisipan, atau hapusan karakter).
fn is_one_edit_apart(a: &[char], b: &[char]) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if long.len() - short.len() > 1 {
        return false;
    }
    let prefix = short.iter().zip(long).take_while(|(x, y)| x == y).count();
    if short.len() == long.len() {
        prefix < short.len() && short[prefix + 1..] == long[prefix + 1..]
    } else {
        short[prefix..] == long[prefix + 1..]
    }
}

pub fn strip_column_affixes(s: &str) -> &str {
    let mut curr = s;
    for prefix in [
        "id_", "no_", "nomor_", "kd_", "kode_", "cd_", "num_", "txt_", "val_",
    ] {
        if let Some(rest) = curr.strip_prefix(prefix) {
            if !rest.is_empty() {
                curr = rest;
                break;
            }
        }
    }
    for suffix in [
        "_id", "_no", "_nomor", "_kd", "_kode", "_code", "_num", "_number", "_val",
    ] {
        if let Some(rest) = curr.strip_suffix(suffix) {
            if !rest.is_empty() {
                curr = rest;
                break;
            }
        }
    }
    curr
}

/// Pecah nama kolom menjadi token-token kata (snake_case, kebab-case, camelCase, dsb.)
pub fn column_tokens(s: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let lower = s.to_lowercase();
    for part in lower.split(['_', '-', '.', ' ']) {
        let clean = strip_column_affixes(part);
        if !clean.is_empty() {
            tokens.push(clean.to_string());
        }
        if clean != part && !part.is_empty() {
            tokens.push(part.to_string());
        }
    }
    // Pisahkan camelCase juga (e.g. deviceImei -> device, imei)
    let mut curr = String::new();
    for ch in s.chars() {
        if ch.is_uppercase() && !curr.is_empty() {
            let lower_curr = curr.to_lowercase();
            tokens.push(lower_curr);
            curr.clear();
        }
        if ch.is_alphanumeric() {
            curr.push(ch);
        } else if !curr.is_empty() {
            let lower_curr = curr.to_lowercase();
            tokens.push(lower_curr);
            curr.clear();
        }
    }
    if !curr.is_empty() {
        tokens.push(curr.to_lowercase());
    }
    tokens.retain(|t| !t.is_empty());
    tokens
}

/// Hitung tingkat kemiripan (similarity) antara dua nama kolom.
/// Mengembalikan `Some((score, reason))` bila ada kecocokan atau kemiripan yang cukup kuat.
pub fn column_similarity(a: &str, b: &str) -> Option<(f32, String)> {
    similarity(&ColumnFeatures::new(a), &ColumnFeatures::new(b))
}

/// Turunan nama kolom yang dipakai `similarity`, dihitung sekali per nama agar
/// perbandingan berulang tidak mengalokasi ulang.
struct ColumnFeatures<'a> {
    name: &'a str,
    lower: String,
    /// `lower` tanpa prefix/suffix umum (`no_`, `_code`, ...).
    clean: String,
    lower_chars: Vec<char>,
    /// Token kata beserta penanda "cukup spesifik untuk dicocokkan".
    tokens: Vec<(String, bool)>,
}

impl<'a> ColumnFeatures<'a> {
    fn new(name: &'a str) -> Self {
        let lower = name.to_lowercase();
        let clean = strip_column_affixes(&lower).to_string();
        let lower_chars = lower.chars().collect();
        let tokens = column_tokens(name)
            .into_iter()
            .map(|t| {
                let significant = t.len() >= 3 && !is_generic_column_name(&t);
                (t, significant)
            })
            .collect();
        Self {
            name,
            lower,
            clean,
            lower_chars,
            tokens,
        }
    }
}

fn similarity(a: &ColumnFeatures, b: &ColumnFeatures) -> Option<(f32, String)> {
    let b_name = b.name;

    // 1. Nama sama persis (case-insensitive)
    if a.lower == b.lower {
        return Some((0.95, format!("Matching column `{b_name}`")));
    }

    // 2. Identik setelah pembersihan prefix/suffix (misal `no_imei` vs `imei`, `id_pelanggan` vs `pelanggan_id`)
    if a.clean == b.clean && !a.clean.is_empty() {
        return Some((0.90, format!("Matching column identifier `{b_name}`")));
    }

    // 3. Substring / contains (misal `device_imei` mengandung `imei`, atau `nomor_imei`)
    let a_stem = if a.clean.len() >= 3 {
        &a.clean
    } else {
        &a.lower
    };
    let b_stem = if b.clean.len() >= 3 {
        &b.clean
    } else {
        &b.lower
    };

    if a_stem.len() >= 3 && (b.lower.contains(a_stem.as_str()) || b.clean.contains(a_stem.as_str()))
    {
        return Some((0.85, format!("Similar column `{b_name}`")));
    }
    if b_stem.len() >= 3 && (a.lower.contains(b_stem.as_str()) || a.clean.contains(b_stem.as_str()))
    {
        return Some((0.85, format!("Similar column `{b_name}`")));
    }

    // 4. Token / keyword intersection (misal `device_imei` dan `tracker_imei` berbagi kata kunci `imei`)
    for (tok_a, significant) in &a.tokens {
        if *significant && b.tokens.iter().any(|(tok_b, _)| tok_b == tok_a) {
            return Some((
                0.82,
                format!("Shared column keyword `{tok_a}` in `{b_name}`"),
            ));
        }
    }

    // 5. Levenshtein edit distance (typo atau selisih 1 karakter bila panjang >= 4)
    if a.lower.len() >= 4 && b.lower.len() >= 4 && is_one_edit_apart(&a.lower_chars, &b.lower_chars)
    {
        return Some((0.78, format!("Close spelling match `{b_name}`")));
    }

    None
}

/// Saran relasi untuk satu kolom tertentu di tabel target berdasarkan slice nodes dan relasi virtual.
pub fn suggest_relations_for_column_data(
    nodes: &[DiagramNode],
    virtual_relations: &[VirtualRelation],
    target_table: &str,
    target_column: &str,
) -> Vec<RelationSuggestion> {
    let tables: Vec<TableInfo> = nodes.iter().map(TableInfo::new).collect();
    let Some(target_info) = tables.iter().find(|t| t.node.id == target_table) else {
        return Vec::new();
    };
    if !target_info
        .node
        .columns
        .iter()
        .any(|c| c.eq_ignore_ascii_case(target_column))
    {
        return Vec::new();
    }

    let mut out: Vec<RelationSuggestion> = Vec::new();
    let target_col_lower = target_column.to_lowercase();
    let is_generic = is_generic_column_name(target_column);

    // 1. Target table sebagai CHILD: target_column mengarah ke tabel PARENT lain.
    for parent in tables.iter().filter(|t| t.node.id != target_info.node.id) {
        if let Some((target_pk, score, reason)) =
            match_parent(&target_col_lower, target_column, target_info, parent)
        {
            if types_compatible(
                target_info.type_of(target_column),
                parent.type_of(&target_pk),
            ) && !is_already_related(
                nodes,
                virtual_relations,
                &target_info.node.id,
                target_column,
                &parent.node.id,
                &target_pk,
            ) {
                out.push(RelationSuggestion {
                    relation: VirtualRelation {
                        child: target_info.node.id.clone(),
                        child_column: target_column.to_string(),
                        parent: parent.node.id.clone(),
                        parent_column: target_pk,
                        origin: RelationOrigin::Inferred,
                    },
                    score,
                    reason,
                });
            }
        }
    }

    // 2. Target table sebagai PARENT: kolom di tabel CHILD lain mengarah ke target_column.
    for other in tables.iter().filter(|t| t.node.id != target_info.node.id) {
        for other_col in &other.node.columns {
            let other_lower = other_col.to_lowercase();
            if let Some((matched_target, score, reason)) =
                match_parent(&other_lower, other_col, other, target_info)
            {
                if matched_target.eq_ignore_ascii_case(target_column)
                    && types_compatible(
                        other.type_of(other_col),
                        target_info.type_of(target_column),
                    )
                    && !is_already_related(
                        nodes,
                        virtual_relations,
                        &other.node.id,
                        other_col,
                        &target_info.node.id,
                        target_column,
                    )
                {
                    out.push(RelationSuggestion {
                        relation: VirtualRelation {
                            child: other.node.id.clone(),
                            child_column: other_col.clone(),
                            parent: target_info.node.id.clone(),
                            parent_column: target_column.to_string(),
                            origin: RelationOrigin::Inferred,
                        },
                        score,
                        reason,
                    });
                }
            }
        }
    }

    // 3. Similarity Search & Shared Columns:
    //    Cari semua tabel lain yang memiliki kolom dengan nama yang sama atau mirip
    //    (misal `imei`, `no_imei`, `device_imei`, `tracker_imei`, dll).
    if !is_generic {
        for other in tables.iter().filter(|t| t.node.id != target_info.node.id) {
            for other_col in &other.node.columns {
                let Some((sim_score, sim_reason)) = column_similarity(target_column, other_col)
                else {
                    continue;
                };

                let compatible =
                    types_compatible(target_info.type_of(target_column), other.type_of(other_col));
                let (score, type_note) = if compatible {
                    (sim_score, String::new())
                } else {
                    let t1_t = target_info.type_of(target_column).unwrap_or("unknown");
                    let t2_t = other.type_of(other_col).unwrap_or("unknown");
                    ((sim_score - 0.08).max(0.60), format!(" ({t1_t} ~ {t2_t})"))
                };

                let target_is_pk = target_info
                    .pks
                    .iter()
                    .any(|pk| pk.eq_ignore_ascii_case(target_column));
                let other_is_pk = other
                    .pks
                    .iter()
                    .any(|pk| pk.eq_ignore_ascii_case(other_col));

                let (child, child_col, parent, parent_col, reason, final_score) =
                    if other_is_pk && !target_is_pk {
                        (
                            target_info.node.id.clone(),
                            target_column.to_string(),
                            other.node.id.clone(),
                            other_col.clone(),
                            format!(
                                "`{other_col}` is primary key of `{}`{type_note}",
                                other.node.id
                            ),
                            (score + 0.05).min(1.0),
                        )
                    } else if target_is_pk && !other_is_pk {
                        (
                            other.node.id.clone(),
                            other_col.clone(),
                            target_info.node.id.clone(),
                            target_column.to_string(),
                            format!(
                                "`{target_column}` is primary key of `{}`{type_note}",
                                target_info.node.id
                            ),
                            (score + 0.05).min(1.0),
                        )
                    } else {
                        // Keduanya bukan PK atau keduanya PK:
                        // Tetap tampilkan relasi antar tabel dengan kolom yang sama/mirip!
                        (
                            target_info.node.id.clone(),
                            target_column.to_string(),
                            other.node.id.clone(),
                            other_col.clone(),
                            format!("{sim_reason} in `{}`{type_note}", other.node.id),
                            score,
                        )
                    };

                if !is_already_related(
                    nodes,
                    virtual_relations,
                    &child,
                    &child_col,
                    &parent,
                    &parent_col,
                ) {
                    out.push(RelationSuggestion {
                        relation: VirtualRelation {
                            child,
                            child_column: child_col,
                            parent,
                            parent_column: parent_col,
                            origin: RelationOrigin::Inferred,
                        },
                        score: final_score,
                        reason,
                    });
                }
            }
        }
    }

    // Deduplikasi dua arah
    let mut seen = HashSet::new();
    out.retain(|s| {
        let key1 = (
            s.relation.child.clone(),
            s.relation.child_column.clone(),
            s.relation.parent.clone(),
            s.relation.parent_column.clone(),
        );
        let key2 = (
            s.relation.parent.clone(),
            s.relation.parent_column.clone(),
            s.relation.child.clone(),
            s.relation.child_column.clone(),
        );
        if seen.contains(&key1) || seen.contains(&key2) {
            false
        } else {
            seen.insert(key1);
            true
        }
    });

    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.relation.child.cmp(&b.relation.child))
            .then_with(|| a.relation.child_column.cmp(&b.relation.child_column))
    });

    out
}

/// Saran relasi untuk satu kolom tertentu di tabel target.
pub fn suggest_relations_for_column(
    state: &DiagramState,
    target_table: &str,
    target_column: &str,
) -> Vec<RelationSuggestion> {
    suggest_relations_for_column_data(
        &state.nodes,
        &state.virtual_relations,
        target_table,
        target_column,
    )
}

/// Saran relasi antar tabel berdasarkan nama kolom (atau similaritas kolom) di seluruh diagram.
pub fn suggest_relations_by_column_name(
    state: &DiagramState,
    column_name: &str,
) -> Vec<RelationSuggestion> {
    suggest_relations_by_column_name_data(&state.nodes, &state.virtual_relations, column_name)
}

/// Saran relasi antar tabel berdasarkan nama kolom di seluruh diagram menggunakan data murni.
pub fn suggest_relations_by_column_name_data(
    nodes: &[DiagramNode],
    virtual_relations: &[VirtualRelation],
    column_name: &str,
) -> Vec<RelationSuggestion> {
    let mut out = Vec::new();
    let tables: Vec<TableInfo> = nodes.iter().map(TableInfo::new).collect();
    let col_clean = column_name.trim();
    if col_clean.is_empty() {
        return out;
    }

    // Kumpulkan semua pasangan tabel yang memiliki kolom cocok atau mirip
    let mut col_matches: Vec<(&TableInfo, &str)> = Vec::new();
    for t in &tables {
        for col in &t.node.columns {
            if col.eq_ignore_ascii_case(col_clean) || column_similarity(col_clean, col).is_some() {
                col_matches.push((t, col));
            }
        }
    }

    for (i, (t1, c1)) in col_matches.iter().enumerate() {
        for (t2, c2) in &col_matches[(i + 1)..] {
            if t1.node.id == t2.node.id {
                continue;
            }

            let compatible = types_compatible(t1.type_of(c1), t2.type_of(c2));
            let (sim_score, sim_reason) =
                column_similarity(c1, c2).unwrap_or((0.80, format!("Matching `{c1}` / `{c2}`")));

            let (score, type_note) = if compatible {
                (sim_score, String::new())
            } else {
                let t1_t = t1.type_of(c1).unwrap_or("unknown");
                let t2_t = t2.type_of(c2).unwrap_or("unknown");
                ((sim_score - 0.08).max(0.60), format!(" ({t1_t} ~ {t2_t})"))
            };

            let t1_is_pk = t1.pks.iter().any(|pk| pk.eq_ignore_ascii_case(c1));
            let t2_is_pk = t2.pks.iter().any(|pk| pk.eq_ignore_ascii_case(c2));

            let (child, child_col, parent, parent_col, reason, final_score) =
                if t2_is_pk && !t1_is_pk {
                    (
                        t1.node.id.clone(),
                        c1.to_string(),
                        t2.node.id.clone(),
                        c2.to_string(),
                        format!("`{c2}` is primary key of `{}`{type_note}", t2.node.id),
                        (score + 0.05).min(1.0),
                    )
                } else if t1_is_pk && !t2_is_pk {
                    (
                        t2.node.id.clone(),
                        c2.to_string(),
                        t1.node.id.clone(),
                        c1.to_string(),
                        format!("`{c1}` is primary key of `{}`{type_note}", t1.node.id),
                        (score + 0.05).min(1.0),
                    )
                } else {
                    (
                        t1.node.id.clone(),
                        c1.to_string(),
                        t2.node.id.clone(),
                        c2.to_string(),
                        format!("{sim_reason} in `{}`{type_note}", t2.node.id),
                        score,
                    )
                };

            if !is_already_related(
                nodes,
                virtual_relations,
                &child,
                &child_col,
                &parent,
                &parent_col,
            ) {
                out.push(RelationSuggestion {
                    relation: VirtualRelation {
                        child,
                        child_column: child_col,
                        parent,
                        parent_column: parent_col,
                        origin: RelationOrigin::Inferred,
                    },
                    score: final_score,
                    reason,
                });
            }
        }
    }

    // Deduplikasi dua arah
    let mut seen = HashSet::new();
    out.retain(|s| {
        let key1 = (
            s.relation.child.clone(),
            s.relation.child_column.clone(),
            s.relation.parent.clone(),
            s.relation.parent_column.clone(),
        );
        let key2 = (
            s.relation.parent.clone(),
            s.relation.parent_column.clone(),
            s.relation.child.clone(),
            s.relation.child_column.clone(),
        );
        if seen.contains(&key1) || seen.contains(&key2) {
            false
        } else {
            seen.insert(key1);
            true
        }
    });

    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.relation.child.cmp(&b.relation.child))
            .then_with(|| a.relation.child_column.cmp(&b.relation.child_column))
    });

    out
}

/// Saran relasi berdasarkan pencarian nama kolom dinamis di seluruh diagram.
/// Mencari kolom yang sama, mirip, atau berbagi kata kunci dengan `query`,
/// serta menyarankan relasi ke/dari tabel lain (termasuk foreign key / primary key pattern).
pub fn suggest_relations_by_column_search(
    state: &DiagramState,
    query: &str,
) -> Vec<RelationSuggestion> {
    suggest_relations_by_column_search_data(&state.nodes, &state.virtual_relations, query)
}

/// Implementasi murni pencarian saran relasi berbasis nama kolom.
pub fn suggest_relations_by_column_search_data(
    nodes: &[DiagramNode],
    virtual_relations: &[VirtualRelation],
    query: &str,
) -> Vec<RelationSuggestion> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let q_lower = q.to_lowercase();
    let q_clean = strip_column_affixes(&q_lower);

    let tables: Vec<TableInfo> = nodes.iter().map(TableInfo::new).collect();
    let mut out: Vec<RelationSuggestion> = Vec::new();

    // 1. Kumpulkan semua tabel dan kolom di diagram yang relevan dengan query pencarian:
    let mut matched_cols: Vec<(&TableInfo, &str)> = Vec::new();
    for t in &tables {
        for col in &t.node.columns {
            let col_lower = col.to_lowercase();
            let col_clean = strip_column_affixes(&col_lower);
            let is_generic = is_generic_column_name(col);

            let is_match = col.eq_ignore_ascii_case(q)
                || column_similarity(q, col).is_some()
                || (q_clean.len() >= 2 && col_clean.eq_ignore_ascii_case(q_clean))
                || (!is_generic && q_lower.len() >= 2 && col_lower.contains(&q_lower))
                || (!is_generic && col_lower.len() >= 3 && q_lower.contains(&col_lower));

            if is_match {
                matched_cols.push((t, col));
            }
        }
    }

    // 2. Untuk setiap kolom yang cocok, gunakan `suggest_relations_for_column_data`
    //    untuk menemukan tabel tujuan (parent PK, child FK, atau shared column).
    for (t, col) in &matched_cols {
        let col_suggestions =
            suggest_relations_for_column_data(nodes, virtual_relations, &t.node.id, col);
        out.extend(col_suggestions);
    }

    // 3. Pasangkan langsung antar tabel yang sama-sama memiliki kolom yang cocok
    for (i, (t1, c1)) in matched_cols.iter().enumerate() {
        for (t2, c2) in &matched_cols[(i + 1)..] {
            if t1.node.id == t2.node.id {
                continue;
            }
            let compatible = types_compatible(t1.type_of(c1), t2.type_of(c2));
            let (sim_score, sim_reason) =
                column_similarity(c1, c2).unwrap_or((0.85, format!("Matching `{c1}` / `{c2}`")));

            let (score, type_note) = if compatible {
                (sim_score, String::new())
            } else {
                let t1_t = t1.type_of(c1).unwrap_or("unknown");
                let t2_t = t2.type_of(c2).unwrap_or("unknown");
                ((sim_score - 0.08).max(0.60), format!(" ({t1_t} ~ {t2_t})"))
            };

            let t1_is_pk = t1.pks.iter().any(|pk| pk.eq_ignore_ascii_case(c1));
            let t2_is_pk = t2.pks.iter().any(|pk| pk.eq_ignore_ascii_case(c2));

            let (child, child_col, parent, parent_col, reason, final_score) =
                if t2_is_pk && !t1_is_pk {
                    (
                        t1.node.id.clone(),
                        c1.to_string(),
                        t2.node.id.clone(),
                        c2.to_string(),
                        format!("`{c2}` is primary key of `{}`{type_note}", t2.node.id),
                        (score + 0.05).min(1.0),
                    )
                } else if t1_is_pk && !t2_is_pk {
                    (
                        t2.node.id.clone(),
                        c2.to_string(),
                        t1.node.id.clone(),
                        c1.to_string(),
                        format!("`{c1}` is primary key of `{}`{type_note}", t1.node.id),
                        (score + 0.05).min(1.0),
                    )
                } else {
                    (
                        t1.node.id.clone(),
                        c1.to_string(),
                        t2.node.id.clone(),
                        c2.to_string(),
                        format!("{sim_reason} in `{}`{type_note}", t2.node.id),
                        score,
                    )
                };

            if !is_already_related(
                nodes,
                virtual_relations,
                &child,
                &child_col,
                &parent,
                &parent_col,
            ) {
                out.push(RelationSuggestion {
                    relation: VirtualRelation {
                        child,
                        child_column: child_col,
                        parent,
                        parent_column: parent_col,
                        origin: RelationOrigin::Inferred,
                    },
                    score: final_score,
                    reason,
                });
            }
        }
    }

    // 4. Deduplikasi dua arah
    let mut seen = HashSet::new();
    out.retain(|s| {
        let key1 = (
            s.relation.child.clone(),
            s.relation.child_column.clone(),
            s.relation.parent.clone(),
            s.relation.parent_column.clone(),
        );
        let key2 = (
            s.relation.parent.clone(),
            s.relation.parent_column.clone(),
            s.relation.child.clone(),
            s.relation.child_column.clone(),
        );
        if seen.contains(&key1) || seen.contains(&key2) {
            false
        } else {
            seen.insert(key1);
            true
        }
    });

    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.relation.child.cmp(&b.relation.child))
            .then_with(|| a.relation.child_column.cmp(&b.relation.child_column))
    });

    out
}

/// Pecah pola kolom tujuan (dipisah koma, titik koma, atau spasi) menjadi daftar
/// pola lowercase. Contoh: `"created_by_id, updated_by_id"` atau `"*_by_id"`.
pub fn parse_column_patterns(input: &str) -> Vec<String> {
    input
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Pencocokan glob sederhana (`*` = sembarang urutan karakter), case-insensitive.
pub(crate) fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0, 0);
    // Posisi `*` terakhir dan posisi teks saat itu, untuk backtracking.
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// Skor kecocokan satu kolom tujuan terhadap satu kata kunci pencarian.
/// Kata kunci dengan `*` diperlakukan sebagai glob; tanpa `*` dicocokkan secara
/// persis, lalu substring, lalu kemiripan nama (`column_similarity`).
fn dest_column_match(term: &str, col: &str) -> Option<(f32, String)> {
    let col_lower = col.to_lowercase();
    if term.contains('*') {
        return glob_match(term, col).then(|| (0.95, format!("`{col}` matches `{term}`")));
    }
    if col_lower == term {
        return Some((1.0, format!("`{col}` matches `{term}`")));
    }
    if term.len() >= 2 && col_lower.contains(term) {
        // Makin besar porsi nama kolom yang tercakup kata kunci, makin tinggi skornya.
        let coverage = term.len() as f32 / col_lower.len().max(1) as f32;
        return Some((
            0.7 + 0.2 * coverage.min(1.0),
            format!("`{col}` contains `{term}`"),
        ));
    }
    column_similarity(term, col).map(|(score, _)| {
        (
            (score * 0.85).min(0.85),
            format!("`{col}` is similar to `{term}`"),
        )
    })
}

/// Tebakan kolom tujuan saat kata kunci kosong: kolom yang lazim mereferensikan
/// `source_table.source_column`, misalnya `user_id`, `owner_user_id`, atau
/// `created_by_id` untuk tabel pengguna.
fn dest_column_guess(source_table: &str, source_column: &str, col: &str) -> Option<(f32, String)> {
    let table = crate::diagram_links::local_name(source_table);
    let table = table.rsplit('.').next().unwrap_or(table).to_lowercase();
    let entity = singular(strip_table_prefix(&table));
    if entity.is_empty() {
        return None;
    }
    let src_col = source_column.to_lowercase();
    let col_lower = col.to_lowercase();
    let fk = format!("{entity}_{src_col}");
    if col_lower == fk || col_lower == format!("{entity}{src_col}") {
        return Some((1.0, format!("`{col}` follows the `{fk}` convention")));
    }
    if col_lower.ends_with(&format!("_{fk}")) {
        return Some((0.9, format!("`{col}` ends with `{fk}`")));
    }
    let tokens = column_tokens(col);
    let refers_entity = tokens.iter().any(|t| *t == entity || singular(t) == entity);
    if refers_entity && (col_lower.ends_with("_id") || col_lower.ends_with(&src_col)) {
        return Some((0.8, format!("`{col}` mentions `{entity}`")));
    }
    // Kolom audit (`created_by_id`, `updated_by`) hampir selalu mengarah ke tabel pengguna.
    const PEOPLE: &[&str] = &[
        "user", "account", "member", "employee", "staff", "admin", "person",
    ];
    let is_people = PEOPLE.iter().any(|p| entity.contains(p));
    if is_people && (col_lower.ends_with("_by_id") || col_lower.ends_with("_by")) {
        return Some((0.8, format!("`{col}` looks like an audit column")));
    }
    None
}

/// Saran relasi Source → Destination: setiap kolom di tabel tujuan yang cocok
/// dengan `dest_query` dijadikan child yang mereferensikan
/// `source_table.source_column`. `dest_query` berisi kata kunci dipisah koma/spasi;
/// dicocokkan persis, glob (`*_by_id`), substring, atau kemiripan nama. Bila kosong,
/// dipakai tebakan konvensi FK (`user_id`, `*_by_id` untuk tabel pengguna).
/// `dest_table = None` berarti semua tabel di diagram.
pub fn suggest_relations_source_to_destination_data(
    nodes: &[DiagramNode],
    virtual_relations: &[VirtualRelation],
    source_table: &str,
    source_column: &str,
    dest_table: Option<&str>,
    dest_query: &str,
) -> Vec<RelationSuggestion> {
    let terms = parse_column_patterns(dest_query);
    let Some(source) = nodes.iter().find(|n| n.id == source_table) else {
        return Vec::new();
    };
    if !source.columns.iter().any(|c| c == source_column) {
        return Vec::new();
    }
    let source_type = source
        .column_info(source_column)
        .map(|c| c.type_name.as_str())
        .filter(|t| !t.is_empty());

    let mut out = Vec::new();
    for node in nodes {
        if dest_table.is_some_and(|d| d != node.id) {
            continue;
        }
        for col in &node.columns {
            if node.id == source_table && col == source_column {
                continue;
            }
            let matched = if terms.is_empty() {
                dest_column_guess(source_table, source_column, col)
            } else {
                terms
                    .iter()
                    .filter_map(|t| dest_column_match(t, col))
                    .max_by(|a, b| a.0.total_cmp(&b.0))
            };
            let Some((mut score, mut reason)) = matched else {
                continue;
            };
            if is_already_related(
                nodes,
                virtual_relations,
                &node.id,
                col,
                source_table,
                source_column,
            ) {
                continue;
            }
            let dest_type = node
                .column_info(col)
                .map(|c| c.type_name.as_str())
                .filter(|t| !t.is_empty());
            if !types_compatible(dest_type, source_type) {
                // Tebakan tanpa kata kunci dengan tipe berbeda terlalu berisik.
                if terms.is_empty() {
                    continue;
                }
                score -= 0.1;
                reason.push_str(&format!(
                    " ({} ~ {})",
                    dest_type.unwrap_or("unknown"),
                    source_type.unwrap_or("unknown")
                ));
            }
            out.push(RelationSuggestion {
                relation: VirtualRelation {
                    child: node.id.clone(),
                    child_column: col.clone(),
                    parent: source_table.to_string(),
                    parent_column: source_column.to_string(),
                    origin: RelationOrigin::Inferred,
                },
                score,
                reason,
            });
        }
    }

    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.relation.child.cmp(&b.relation.child))
            .then_with(|| a.relation.child_column.cmp(&b.relation.child_column))
    });
    out
}

/// Dapatkan nama database asal sebuah tabel / node id.
pub fn table_database_name<'a>(
    nodes: &'a [DiagramNode],
    linked_databases: &'a [LinkedDatabase],
    table_id: &str,
) -> Option<&'a str> {
    if let Some(node) = nodes.iter().find(|n| n.id == table_id) {
        if let Some(db) = &node.database_name {
            let trimmed = db.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    if let Some(link_id) = crate::diagram_links::link_id_of(table_id) {
        if let Some(link) = linked_databases.iter().find(|l| l.link_id == link_id) {
            let trimmed = link.database_name.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    // Fallback: cari database_name dari sembarang node host (non-link)
    nodes
        .iter()
        .find(|n| !crate::diagram_links::is_linked_id(&n.id))
        .and_then(|n| n.database_name.as_deref())
        .map(str::trim)
        .filter(|db| !db.is_empty())
}

/// Cek apakah relasi melibatkan database tertentu (child atau parent berada di database tersebut).
pub fn relation_matches_database(
    nodes: &[DiagramNode],
    linked_databases: &[LinkedDatabase],
    relation: &VirtualRelation,
    target_db: &str,
) -> bool {
    let child_db = table_database_name(nodes, linked_databases, &relation.child);
    let parent_db = table_database_name(nodes, linked_databases, &relation.parent);

    child_db.is_some_and(|db| db.eq_ignore_ascii_case(target_db))
        || parent_db.is_some_and(|db| db.eq_ignore_ascii_case(target_db))
}

/// Kumpulkan semua nama database unik yang ada di diagram (termasuk linked databases).
pub fn extract_diagram_databases(
    nodes: &[DiagramNode],
    linked_databases: &[LinkedDatabase],
) -> Vec<String> {
    let mut dbs = Vec::new();
    for node in nodes {
        if let Some(db) = &node.database_name {
            let trimmed = db.trim();
            if !trimmed.is_empty() && !dbs.iter().any(|d: &String| d.eq_ignore_ascii_case(trimmed))
            {
                dbs.push(trimmed.to_string());
            }
        }
    }
    for link in linked_databases {
        let trimmed = link.database_name.trim();
        if !trimmed.is_empty() && !dbs.iter().any(|d: &String| d.eq_ignore_ascii_case(trimmed)) {
            dbs.push(trimmed.to_string());
        }
    }
    dbs.sort_by_key(|a| a.to_lowercase());
    dbs
}

struct TableInfo<'a> {
    node: &'a DiagramNode,
    /// Nama tabel (lowercase) beserta bentuk tunggal / tanpa prefix.
    names: HashSet<String>,
    /// Kolom primary key; `id` bila metadata tidak tersedia tapi kolomnya ada.
    pks: Vec<String>,
}

impl<'a> TableInfo<'a> {
    fn new(node: &'a DiagramNode) -> Self {
        let lower = node.id.to_lowercase();
        let base = strip_table_prefix(&lower).to_string();
        let names = [singular(&lower), singular(&base), lower, base]
            .into_iter()
            .filter(|n| !n.is_empty())
            .collect();
        let mut pks: Vec<String> = node
            .column_meta
            .iter()
            .filter(|c| c.is_pk)
            .map(|c| c.name.clone())
            .collect();
        if pks.is_empty()
            && let Some(id) = node.columns.iter().find(|c| c.eq_ignore_ascii_case("id"))
        {
            pks.push(id.clone());
        }
        Self { node, names, pks }
    }

    fn type_of(&self, column: &str) -> Option<&str> {
        self.node
            .column_info(column)
            .map(|c| c.type_name.as_str())
            .filter(|t| !t.is_empty())
    }

    fn has_column(&self, column: &str) -> Option<String> {
        self.node
            .columns
            .iter()
            .find(|c| c.eq_ignore_ascii_case(column))
            .cloned()
    }

    fn matches_name(&self, stem: &str) -> bool {
        !stem.is_empty() && (self.names.contains(stem) || self.names.contains(&singular(stem)))
    }
}

/// Bagian nama tabel dari kolom FK: `customer_id`, `id_customer`, `customerid`.
fn fk_stem(lower: &str) -> Option<&str> {
    lower
        .strip_suffix("_id")
        .or_else(|| lower.strip_prefix("id_"))
        .or_else(|| lower.strip_suffix("id").filter(|s| s.len() >= 2))
}

/// Kolom `column` di `child` mengarah ke `parent`? Kembalikan kolom target,
/// skor, dan alasan.
fn match_parent(
    lower: &str,
    column: &str,
    child: &TableInfo,
    parent: &TableInfo,
) -> Option<(String, f32, String)> {
    // 1. Nama kolom = nama tabel + id: `customer_id`, `customerid`, `id_customer`.
    if let Some(stem) = fk_stem(lower)
        && parent.matches_name(stem)
    {
        let target = if parent.pks.len() == 1 {
            Some(parent.pks[0].clone())
        } else {
            parent
                .has_column(column)
                .or_else(|| parent.has_column("id"))
        };
        if let Some(target) = target {
            return Some((
                target,
                0.95,
                format!("`{column}` matches table name `{}`", parent.node.id),
            ));
        }
    }

    // 2. Nama kolom sama dengan primary key tunggal tabel lain (`id_user`,
    //    `imei`). `id` polos terlalu umum dan dilewati. Bila kolom itu juga PK
    //    tunggal di child, arahnya ambigu (1:1) sehingga tidak disarankan.
    if parent.pks.len() == 1 {
        let pk = &parent.pks[0];
        let child_sole_pk = child.pks.len() == 1 && child.pks[0].eq_ignore_ascii_case(column);
        if !pk.eq_ignore_ascii_case("id") && pk.eq_ignore_ascii_case(column) && !child_sole_pk {
            return Some((
                pk.clone(),
                0.85,
                format!("`{column}` is the primary key of `{}`", parent.node.id),
            ));
        }
    }
    None
}

/// Tipe dianggap cocok bila salah satunya tidak diketahui atau keluarganya sama.
fn types_compatible(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => type_family(a) == type_family(b),
        _ => true,
    }
}

fn type_family(raw: &str) -> String {
    let t = raw.to_lowercase();
    let base = t
        .split(|c: char| c == '(' || c.is_whitespace())
        .next()
        .unwrap_or("")
        .to_string();
    const INTS: &[&str] = &[
        "int",
        "integer",
        "bigint",
        "smallint",
        "tinyint",
        "mediumint",
        "serial",
        "bigserial",
        "smallserial",
        "int2",
        "int4",
        "int8",
        "number",
        "numeric",
        "decimal",
    ];
    const TEXTS: &[&str] = &[
        "char",
        "varchar",
        "character",
        "text",
        "string",
        "nvarchar",
        "nchar",
        "bpchar",
        "tinytext",
        "mediumtext",
        "longtext",
        "citext",
    ];
    if INTS.contains(&base.as_str()) {
        "int".to_string()
    } else if TEXTS.contains(&base.as_str()) {
        "text".to_string()
    } else {
        base
    }
}

/// Buang prefix nama tabel yang umum: `tbl_user` -> `user`.
fn strip_table_prefix(name: &str) -> &str {
    for prefix in ["tbl_", "tb_", "mst_", "ms_", "m_", "t_"] {
        if let Some(rest) = name.strip_prefix(prefix)
            && !rest.is_empty()
        {
            return rest;
        }
    }
    name
}

/// Bentuk tunggal sederhana (Inggris): `categories` -> `category`,
/// `boxes` -> `box`, `users` -> `user`.
fn singular(word: &str) -> String {
    if let Some(stem) = word.strip_suffix("ies")
        && !stem.is_empty()
    {
        return format!("{stem}y");
    }
    for suffix in ["sses", "xes", "ches", "shes"] {
        if word.ends_with(suffix) {
            return word[..word.len() - 2].to_string();
        }
    }
    if word.len() > 1 && word.ends_with('s') && !word.ends_with("ss") {
        return word[..word.len() - 1].to_string();
    }
    word.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::DiagramColumn;

    fn node(id: &str, cols: &[(&str, &str, bool)]) -> DiagramNode {
        DiagramNode {
            id: id.into(),
            title: id.into(),
            pos: eframe::egui::Pos2::ZERO,
            size: eframe::egui::Vec2::ZERO,
            columns: cols.iter().map(|c| c.0.to_string()).collect(),
            foreign_keys: Vec::new(),
            group_ids: Vec::new(),
            group_id: None,
            column_meta: cols
                .iter()
                .map(|(n, t, pk)| DiagramColumn {
                    name: n.to_string(),
                    type_name: t.to_string(),
                    is_pk: *pk,
                    nullable: Some(true),
                })
                .collect(),
            detached: false,
            database_name: None,
            connection_id: None,
            connection_name: None,
            hidden_columns: Vec::new(),
            keys_only: false,
            design: None,
        }
    }

    fn state(nodes: Vec<DiagramNode>) -> DiagramState {
        DiagramState {
            nodes,
            ..Default::default()
        }
    }

    fn pairs(s: &[RelationSuggestion]) -> Vec<String> {
        s.iter()
            .map(|s| {
                let r = &s.relation;
                format!(
                    "{}.{}->{}.{}",
                    r.child, r.child_column, r.parent, r.parent_column
                )
            })
            .collect()
    }

    #[test]
    fn suggests_from_table_name_plus_id() {
        let st = state(vec![
            node(
                "customers",
                &[("id", "int", true), ("name", "varchar(50)", false)],
            ),
            node(
                "orders",
                &[("id", "int", true), ("customer_id", "int", false)],
            ),
            node("categories", &[("id", "int", true)]),
            node(
                "products",
                &[("id", "int", true), ("categoryId", "int", false)],
            ),
        ]);
        let got = pairs(&suggest_relations(&st));
        assert!(got.contains(&"orders.customer_id->customers.id".to_string()));
        assert!(got.contains(&"products.categoryId->categories.id".to_string()));
        // `id` polos tidak pernah disarankan.
        assert!(!got.iter().any(|p| p.contains(".id->")));
    }

    #[test]
    fn suggests_indonesian_style_and_shared_primary_key() {
        let st = state(vec![
            node(
                "tbl_user",
                &[("id_user", "bigint", true), ("nama", "varchar(50)", false)],
            ),
            node(
                "kandang",
                &[("id_kandang", "int", true), ("id_user", "bigint", false)],
            ),
            node("devices", &[("imei", "char(30)", true)]),
            node(
                "user_data",
                &[("imei", "char(30)", true), ("user_id", "bigint", true)],
            ),
        ]);
        let got = pairs(&suggest_relations(&st));
        assert!(
            got.contains(&"kandang.id_user->tbl_user.id_user".to_string()),
            "{got:?}"
        );
        assert!(
            got.contains(&"user_data.imei->devices.imei".to_string()),
            "{got:?}"
        );
        assert!(
            got.contains(&"user_data.user_id->tbl_user.id_user".to_string()),
            "{got:?}"
        );
    }

    #[test]
    fn rejects_incompatible_types_and_existing_relations() {
        let mut st = state(vec![
            node("users", &[("id", "int", true)]),
            node("logs", &[("user_id", "varchar(20)", false)]),
            node("posts", &[("user_id", "int", false)]),
        ]);
        st.virtual_relations.push(VirtualRelation {
            child: "posts".into(),
            child_column: "user_id".into(),
            parent: "users".into(),
            parent_column: "id".into(),
            origin: RelationOrigin::Manual,
        });
        assert!(suggest_relations(&st).is_empty());
    }

    #[test]
    fn skips_columns_that_already_have_a_database_fk() {
        let mut orders = node("orders", &[("customer_id", "int", false)]);
        orders
            .foreign_keys
            .push(crate::models::structs::ForeignKey {
                constraint_name: "fk".into(),
                table_name: "orders".into(),
                column_name: "customer_id".into(),
                referenced_table_name: "customers".into(),
                referenced_column_name: "id".into(),
            });
        let st = state(vec![node("customers", &[("id", "int", true)]), orders]);
        assert!(suggest_relations(&st).is_empty());
    }

    #[test]
    fn sole_primary_key_shared_by_two_tables_is_ambiguous() {
        let st = state(vec![
            node("device", &[("imei", "char(30)", true)]),
            node("tracker", &[("imei", "char(30)", true)]),
        ]);
        assert!(suggest_relations(&st).is_empty());
    }

    #[test]
    fn add_virtual_relation_dedupes() {
        let mut st = DiagramState::default();
        let rel = VirtualRelation {
            child: "a".into(),
            child_column: "b_id".into(),
            parent: "b".into(),
            parent_column: "id".into(),
            origin: RelationOrigin::Manual,
        };
        assert!(add_virtual_relation(&mut st, rel.clone()));
        assert!(!add_virtual_relation(&mut st, rel));
        assert_eq!(st.virtual_relations.len(), 1);
    }

    #[test]
    fn singular_handles_common_plurals() {
        assert_eq!(singular("categories"), "category");
        assert_eq!(singular("boxes"), "box");
        assert_eq!(singular("users"), "user");
        assert_eq!(singular("address"), "address");
        assert_eq!(singular("addresses"), "address");
    }

    #[test]
    fn suggests_relations_for_column_both_directions() {
        let st = state(vec![
            node(
                "customers",
                &[("id", "int", true), ("name", "varchar(50)", false)],
            ),
            node(
                "orders",
                &[("id", "int", true), ("customer_id", "int", false)],
            ),
            node(
                "invoices",
                &[("id", "int", true), ("customer_id", "int", false)],
            ),
        ]);

        // 1. Kolom customer_id di tabel orders menemukan customers.id dan invoices.customer_id
        let child_suggs = pairs(&suggest_relations_for_column(&st, "orders", "customer_id"));
        assert!(child_suggs.contains(&"orders.customer_id->customers.id".to_string()));
        assert!(child_suggs.contains(&"orders.customer_id->invoices.customer_id".to_string()));

        // 2. Kolom id di tabel customers (sebagai parent) menemukan orders.customer_id dan invoices.customer_id
        let parent_suggs = pairs(&suggest_relations_for_column(&st, "customers", "id"));
        assert!(parent_suggs.contains(&"orders.customer_id->customers.id".to_string()));
        assert!(parent_suggs.contains(&"invoices.customer_id->customers.id".to_string()));
    }

    #[test]
    fn suggests_relations_for_shared_non_generic_column() {
        let st = state(vec![
            node(
                "products",
                &[("sku", "varchar(20)", true), ("name", "varchar(50)", false)],
            ),
            node(
                "stock",
                &[
                    ("id", "int", true),
                    ("sku", "varchar(20)", false),
                    ("qty", "int", false),
                ],
            ),
        ]);

        let suggs = pairs(&suggest_relations_for_column(&st, "stock", "sku"));
        assert!(suggs.contains(&"stock.sku->products.sku".to_string()));

        let parent_suggs = pairs(&suggest_relations_for_column(&st, "products", "sku"));
        assert!(parent_suggs.contains(&"stock.sku->products.sku".to_string()));
    }

    #[test]
    fn test_similarity_search_finds_all_imei_tables() {
        let st = state(vec![
            node(
                "devices",
                &[("id", "int", true), ("imei", "varchar(20)", false)],
            ),
            node(
                "trackers",
                &[("id", "int", true), ("imei", "varchar(20)", false)],
            ),
            node(
                "gps_logs",
                &[
                    ("id", "bigint", true),
                    ("device_imei", "varchar(20)", false),
                ],
            ),
            node(
                "sim_cards",
                &[("id", "int", true), ("no_imei", "varchar(20)", false)],
            ),
            node(
                "telemetry",
                &[("id", "bigint", true), ("imei", "bigint", false)],
            ),
            node(
                "vehicle_units",
                &[("id", "int", true), ("vehicle_imei", "varchar(20)", false)],
            ),
            node(
                "users",
                &[("id", "int", true), ("name", "varchar(50)", false)],
            ),
        ]);

        let suggs = suggest_relations_for_column(&st, "devices", "imei");
        let sugg_pairs = pairs(&suggs);

        // Harus menemukan trackers (imei exact), gps_logs (device_imei), sim_cards (no_imei),
        // telemetry (imei bigint), dan vehicle_units (vehicle_imei keyword)
        assert!(
            sugg_pairs.iter().any(|p| p.contains("trackers")),
            "Must match trackers. Pairs: {sugg_pairs:?}"
        );
        assert!(
            sugg_pairs.iter().any(|p| p.contains("gps_logs")),
            "Must match gps_logs (device_imei). Pairs: {sugg_pairs:?}"
        );
        assert!(
            sugg_pairs.iter().any(|p| p.contains("sim_cards")),
            "Must match sim_cards (no_imei). Pairs: {sugg_pairs:?}"
        );
        assert!(
            sugg_pairs.iter().any(|p| p.contains("telemetry")),
            "Must match telemetry (bigint type tolerance). Pairs: {sugg_pairs:?}"
        );
        assert!(
            sugg_pairs.iter().any(|p| p.contains("vehicle_units")),
            "Must match vehicle_units (vehicle_imei token). Pairs: {sugg_pairs:?}"
        );
        // Tidak boleh cocok dengan users (yang tidak punya imei)
        assert!(
            !sugg_pairs.iter().any(|p| p.contains("users")),
            "Must not match users"
        );

        // Uji juga pencarian eksplisit berdasarkan nama kolom `imei` di seluruh diagram
        let col_suggs = suggest_relations_by_column_name(&st, "imei");
        let col_pairs = pairs(&col_suggs);
        assert!(
            !col_pairs.is_empty(),
            "Must find relations by column name 'imei'"
        );
        assert!(
            col_pairs
                .iter()
                .any(|p| p.contains("devices") && p.contains("trackers"))
        );
        assert!(
            col_pairs
                .iter()
                .any(|p| p.contains("devices") && p.contains("telemetry"))
        );
    }

    #[test]
    fn test_suggest_relations_by_column_search_user_id() {
        let st = state(vec![
            node(
                "temp_report_td",
                &[
                    ("id", "bigint", true),
                    ("temp_report_id", "bigint", true),
                    ("user_id", "bigint", true),
                ],
            ),
            node(
                "users",
                &[("id", "bigint", true), ("name", "varchar(50)", false)],
            ),
            node(
                "devices",
                &[
                    ("id", "int", true),
                    ("user_id", "bigint", false),
                    ("imei", "varchar(20)", false),
                ],
            ),
            node(
                "orders",
                &[("id", "int", true), ("id_user", "bigint", false)],
            ),
        ]);

        // Saat mencari "user_id":
        let results = suggest_relations_by_column_search(&st, "user_id");
        let p = pairs(&results);

        // 1. temp_report_td.user_id -> users.id (FK pattern ke parent users)
        assert!(
            p.iter()
                .any(|s| s.contains("temp_report_td") && s.contains("users")),
            "Must link temp_report_td to users. Found: {p:?}"
        );
        // 2. devices.user_id -> users.id (FK pattern ke parent users)
        assert!(
            p.iter()
                .any(|s| s.contains("devices") && s.contains("users")),
            "Must link devices to users. Found: {p:?}"
        );
        // 3. orders.id_user -> users.id (similar stem match ke parent users)
        assert!(
            p.iter()
                .any(|s| s.contains("orders") && s.contains("users")),
            "Must link orders to users. Found: {p:?}"
        );
        // 4. temp_report_td.user_id <-> devices.user_id (shared column)
        assert!(
            p.iter()
                .any(|s| s.contains("temp_report_td") && s.contains("devices")),
            "Must link temp_report_td and devices. Found: {p:?}"
        );
    }

    #[test]
    fn test_relation_matches_database_filter() {
        let mut node_a = node("orders", &[("id", "int", true), ("user_id", "int", false)]);
        node_a.database_name = Some("voltunes_chick".to_string());

        let mut node_b = node("users", &[("id", "int", true), ("name", "text", false)]);
        node_b.database_name = Some("auth_db".to_string());

        let mut node_c = node("logs", &[("id", "int", true), ("msg", "text", false)]);
        node_c.database_name = Some("logs_db".to_string());

        let nodes = vec![node_a, node_b, node_c];
        let linked = Vec::new();

        let rel_ab = VirtualRelation {
            child: "orders".to_string(),
            child_column: "user_id".to_string(),
            parent: "users".to_string(),
            parent_column: "id".to_string(),
            origin: RelationOrigin::Inferred,
        };

        let rel_bc = VirtualRelation {
            child: "users".to_string(),
            child_column: "id".to_string(),
            parent: "logs".to_string(),
            parent_column: "id".to_string(),
            origin: RelationOrigin::Inferred,
        };

        // voltunes_chick: child orders ada di voltunes_chick
        assert!(relation_matches_database(
            &nodes,
            &linked,
            &rel_ab,
            "voltunes_chick"
        ));
        assert!(!relation_matches_database(
            &nodes,
            &linked,
            &rel_bc,
            "voltunes_chick"
        ));

        // auth_db: rel_ab (parent users) dan rel_bc (child users) sama-sama cocok
        assert!(relation_matches_database(
            &nodes, &linked, &rel_ab, "auth_db"
        ));
        assert!(relation_matches_database(
            &nodes, &linked, &rel_bc, "auth_db"
        ));

        // logs_db: rel_bc cocok (parent logs), rel_ab tidak
        assert!(!relation_matches_database(
            &nodes, &linked, &rel_ab, "logs_db"
        ));
        assert!(relation_matches_database(
            &nodes, &linked, &rel_bc, "logs_db"
        ));

        // Case-insensitive test
        assert!(relation_matches_database(
            &nodes,
            &linked,
            &rel_ab,
            "VOLTUNES_CHICK"
        ));

        // extract_diagram_databases
        let dbs = extract_diagram_databases(&nodes, &linked);
        assert_eq!(dbs, vec!["auth_db", "logs_db", "voltunes_chick"]);
    }

    #[test]
    fn source_to_destination_links_audit_columns_to_users_id() {
        let nodes = vec![
            node(
                "users",
                &[("id", "bigint", true), ("created_by_id", "bigint", false)],
            ),
            node(
                "orders",
                &[
                    ("id", "bigint", true),
                    ("created_by_id", "bigint", false),
                    ("updated_by_id", "bigint", false),
                    ("deleted_by_id", "bigint", false),
                    ("customer_id", "bigint", false),
                ],
            ),
            node(
                "tags",
                &[("id", "int", true), ("created_by_id", "varchar(36)", false)],
            ),
        ];

        let explicit = suggest_relations_source_to_destination_data(
            &nodes,
            &[],
            "users",
            "id",
            None,
            "created_by_id, updated_by_id deleted_by_id",
        );
        let got = pairs(&explicit);
        assert_eq!(got.len(), 5);
        for want in [
            "orders.created_by_id->users.id",
            "orders.updated_by_id->users.id",
            "orders.deleted_by_id->users.id",
            "users.created_by_id->users.id",
            "tags.created_by_id->users.id",
        ] {
            assert!(got.contains(&want.to_string()), "missing {want}: {got:?}");
        }
        assert!(!got.iter().any(|p| p.contains("customer_id")));
        // Tipe tidak cocok (varchar vs bigint) tetap tampil dengan skor lebih rendah.
        let tags = explicit
            .iter()
            .find(|s| s.relation.child == "tags")
            .unwrap();
        assert!(tags.score < 1.0);

        // Wildcard + tabel tujuan tertentu.
        let wild = suggest_relations_source_to_destination_data(
            &nodes,
            &[],
            "users",
            "id",
            Some("orders"),
            "*_BY_ID",
        );
        assert_eq!(pairs(&wild).len(), 3);

        // Relasi yang sudah ada tidak disarankan lagi.
        let existing = vec![explicit[0].relation.clone()];
        let again = suggest_relations_source_to_destination_data(
            &nodes,
            &existing,
            "users",
            "id",
            None,
            "created_by_id, updated_by_id, deleted_by_id",
        );
        assert_eq!(again.len(), 4);

        // Kata kunci kosong: tebakan konvensi (kolom audit untuk tabel pengguna),
        // tipe yang tidak cocok (tags.created_by_id varchar) dilewati.
        let guessed = pairs(&suggest_relations_source_to_destination_data(
            &nodes,
            &[],
            "users",
            "id",
            None,
            " ,",
        ));
        assert_eq!(guessed.len(), 4, "{guessed:?}");
        assert!(!guessed.iter().any(|p| p.starts_with("tags.")));
        assert!(!guessed.iter().any(|p| p.contains("customer_id")));

        // Kata kunci sebagian dicocokkan lewat substring / kemiripan.
        let partial = suggest_relations_source_to_destination_data(
            &nodes,
            &[],
            "users",
            "id",
            Some("orders"),
            "created",
        );
        assert_eq!(pairs(&partial), vec!["orders.created_by_id->users.id"]);
        assert!(partial[0].score < 1.0);
        assert!(
            suggest_relations_source_to_destination_data(
                &nodes,
                &[],
                "users",
                "missing",
                None,
                "created_by_id"
            )
            .is_empty()
        );
    }

    #[test]
    fn glob_match_basics() {
        assert!(glob_match("*_by_id", "created_by_id"));
        assert!(glob_match("created_*", "CREATED_BY_ID"));
        assert!(glob_match("*by*", "updated_by_id"));
        assert!(!glob_match("*_by_id", "customer_id"));
        assert!(!glob_match("created_by_id", "created_by_id2"));
    }

    // --- Implementasi lama (O(kolom^2)) dipertahankan sebagai pembanding ---

    fn levenshtein(a: &str, b: &str) -> usize {
        let a_chars: Vec<char> = a.chars().collect();
        let b_chars: Vec<char> = b.chars().collect();
        let a_len = a_chars.len();
        let b_len = b_chars.len();
        if a_len == 0 {
            return b_len;
        }
        if b_len == 0 {
            return a_len;
        }

        let mut prev_row: Vec<usize> = (0..=b_len).collect();
        let mut curr_row: Vec<usize> = vec![0; b_len + 1];

        for (i, ca) in a_chars.iter().enumerate() {
            curr_row[0] = i + 1;
            for (j, cb) in b_chars.iter().enumerate() {
                let cost = if ca == cb { 0 } else { 1 };
                curr_row[j + 1] = (curr_row[j] + 1)
                    .min(prev_row[j + 1] + 1)
                    .min(prev_row[j] + cost);
            }
            prev_row.copy_from_slice(&curr_row);
        }
        prev_row[b_len]
    }

    fn naive_column_similarity(a: &str, b: &str) -> Option<(f32, String)> {
        let a_lower = a.to_lowercase();
        let b_lower = b.to_lowercase();

        // 1. Nama sama persis (case-insensitive)
        if a_lower == b_lower {
            return Some((0.95, format!("Matching column `{b}`")));
        }

        let a_clean = strip_column_affixes(&a_lower);
        let b_clean = strip_column_affixes(&b_lower);

        // 2. Identik setelah pembersihan prefix/suffix (misal `no_imei` vs `imei`, `id_pelanggan` vs `pelanggan_id`)
        if a_clean == b_clean && !a_clean.is_empty() {
            return Some((0.90, format!("Matching column identifier `{b}`")));
        }

        // 3. Substring / contains (misal `device_imei` mengandung `imei`, atau `nomor_imei`)
        let a_stem = if a_clean.len() >= 3 {
            a_clean
        } else {
            &a_lower
        };
        let b_stem = if b_clean.len() >= 3 {
            b_clean
        } else {
            &b_lower
        };

        if a_stem.len() >= 3 && (b_lower.contains(a_stem) || b_clean.contains(a_stem)) {
            return Some((0.85, format!("Similar column `{b}`")));
        }
        if b_stem.len() >= 3 && (a_lower.contains(b_stem) || a_clean.contains(b_stem)) {
            return Some((0.85, format!("Similar column `{b}`")));
        }

        // 4. Token / keyword intersection (misal `device_imei` dan `tracker_imei` berbagi kata kunci `imei`)
        let a_tokens = column_tokens(a);
        let b_tokens = column_tokens(b);
        for tok_a in &a_tokens {
            if tok_a.len() >= 3 && !is_generic_column_name(tok_a) {
                if b_tokens.iter().any(|tok_b| tok_b == tok_a) {
                    return Some((0.82, format!("Shared column keyword `{tok_a}` in `{b}`")));
                }
            }
        }

        // 5. Levenshtein edit distance (typo atau selisih 1 karakter bila panjang >= 4)
        if a_lower.len() >= 4 && b_lower.len() >= 4 {
            let dist = levenshtein(&a_lower, &b_lower);
            if dist == 1 {
                return Some((0.78, format!("Close spelling match `{b}`")));
            }
        }

        None
    }

    fn naive_suggest_relations(state: &DiagramState) -> Vec<RelationSuggestion> {
        let tables: Vec<TableInfo> = state.nodes.iter().map(TableInfo::new).collect();
        let mut out: Vec<RelationSuggestion> = Vec::new();

        // 1. Relasi berbasis Foreign Key pattern (misal `customer_id` -> `customers.id`)
        for child in &tables {
            for column in &child.node.columns {
                if child.node.is_fk_column(column)
                    || state
                        .virtual_relations
                        .iter()
                        .any(|r| r.child == child.node.id && r.child_column == *column)
                {
                    continue;
                }
                let lower = column.to_lowercase();
                let mut best: Option<RelationSuggestion> = None;
                for parent in tables.iter().filter(|t| t.node.id != child.node.id) {
                    let Some((target, score, reason)) = match_parent(&lower, column, child, parent)
                    else {
                        continue;
                    };
                    if !types_compatible(child.type_of(column), parent.type_of(&target)) {
                        continue;
                    }
                    if best.as_ref().is_none_or(|b| score > b.score) {
                        best = Some(RelationSuggestion {
                            relation: VirtualRelation {
                                child: child.node.id.clone(),
                                child_column: column.clone(),
                                parent: parent.node.id.clone(),
                                parent_column: target,
                                origin: RelationOrigin::Inferred,
                            },
                            score,
                            reason,
                        });
                    }
                }
                out.extend(best);
            }
        }

        // 2. Relasi berbasis kemiripan nama kolom non-generik antar pasangan tabel (misal `imei`, `sku`, dsb.)
        for (i, t1) in tables.iter().enumerate() {
            for t2 in &tables[(i + 1)..] {
                if t1.node.id == t2.node.id {
                    continue;
                }
                for c1 in &t1.node.columns {
                    if is_generic_column_name(c1) {
                        continue;
                    }
                    // Kolom foreign key berakhiran `_id` atau berawalan `id_` ditangani oleh Section 1
                    if c1.ends_with("_id") || c1.starts_with("id_") {
                        continue;
                    }
                    for c2 in &t2.node.columns {
                        if is_generic_column_name(c2) {
                            continue;
                        }
                        if c2.ends_with("_id") || c2.starts_with("id_") {
                            continue;
                        }
                        let Some((sim_score, sim_reason)) = naive_column_similarity(c1, c2) else {
                            continue;
                        };

                        // Di suggest_relations global, tipe data harus kompatibel
                        if !types_compatible(t1.type_of(c1), t2.type_of(c2)) {
                            continue;
                        }

                        let t1_is_pk = t1.pks.iter().any(|pk| pk.eq_ignore_ascii_case(c1));
                        let t2_is_pk = t2.pks.iter().any(|pk| pk.eq_ignore_ascii_case(c2));

                        // Jika keduanya adalah sole primary key, arahnya ambigu (1:1)
                        if t1.pks.len() == 1 && t2.pks.len() == 1 && t1_is_pk && t2_is_pk {
                            continue;
                        }

                        let (child, child_col, parent, parent_col, reason, final_score) =
                            if t2_is_pk && !t1_is_pk {
                                (
                                    t1.node.id.clone(),
                                    c1.clone(),
                                    t2.node.id.clone(),
                                    c2.clone(),
                                    format!("`{c2}` is primary key of `{}`", t2.node.id),
                                    (sim_score + 0.05).min(1.0),
                                )
                            } else if t1_is_pk && !t2_is_pk {
                                (
                                    t2.node.id.clone(),
                                    c2.clone(),
                                    t1.node.id.clone(),
                                    c1.clone(),
                                    format!("`{c1}` is primary key of `{}`", t1.node.id),
                                    (sim_score + 0.05).min(1.0),
                                )
                            } else {
                                (
                                    t1.node.id.clone(),
                                    c1.clone(),
                                    t2.node.id.clone(),
                                    c2.clone(),
                                    format!("{sim_reason} in `{}`", t2.node.id),
                                    sim_score,
                                )
                            };

                        if !is_already_related(
                            &state.nodes,
                            &state.virtual_relations,
                            &child,
                            &child_col,
                            &parent,
                            &parent_col,
                        ) {
                            out.push(RelationSuggestion {
                                relation: VirtualRelation {
                                    child,
                                    child_column: child_col,
                                    parent,
                                    parent_column: parent_col,
                                    origin: RelationOrigin::Inferred,
                                },
                                score: final_score,
                                reason,
                            });
                        }
                    }
                }
            }
        }

        // Deduplikasi di kedua arah relasi
        let mut seen = HashSet::new();
        out.retain(|s| {
            let key1 = (
                s.relation.child.clone(),
                s.relation.child_column.clone(),
                s.relation.parent.clone(),
                s.relation.parent_column.clone(),
            );
            let key2 = (
                s.relation.parent.clone(),
                s.relation.parent_column.clone(),
                s.relation.child.clone(),
                s.relation.child_column.clone(),
            );
            if seen.contains(&key1) || seen.contains(&key2) {
                false
            } else {
                seen.insert(key1);
                true
            }
        });

        out.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.relation.child.cmp(&b.relation.child))
                .then_with(|| a.relation.child_column.cmp(&b.relation.child_column))
        });
        out
    }

    /// Generator acak deterministik kecil (tanpa dependensi tambahan).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % n
        }
    }

    fn sorted_key(s: &[RelationSuggestion]) -> Vec<String> {
        let mut v: Vec<String> = s
            .iter()
            .map(|s| {
                let r = &s.relation;
                format!(
                    "{}.{}->{}.{} {:.3} {}",
                    r.child, r.child_column, r.parent, r.parent_column, s.score, s.reason
                )
            })
            .collect();
        v.sort();
        v
    }

    fn random_state(seed: u64, table_count: usize) -> DiagramState {
        const TABLES: &[&str] = &[
            "users",
            "tbl_device",
            "orders",
            "order_items",
            "categories",
            "mst_vendor",
            "boxes",
            "tracker",
            "customer",
            "invoice",
            "payments",
            "warehouse",
        ];
        const COLS: &[&str] = &[
            "id",
            "imei",
            "no_imei",
            "device_imei",
            "trackerImei",
            "sku",
            "skus",
            "sku_code",
            "user_id",
            "id_user",
            "userid",
            "customer_id",
            "vendor_id",
            "category_id",
            "name",
            "status",
            "created_at",
            "uuid",
            "uuidx",
            "email",
            "e_mail",
            "phone",
            "phone_no",
            "serial_number",
            "serial_no",
            "invoice_no",
            "kode_gudang",
            "gudang",
            "IMEI",
            "box_id",
            "order_id",
            "tracker_code",
            "plate",
            "plat",
        ];
        const TYPES: &[&str] = &["int", "bigint", "varchar(50)", "text", "", "uuid"];
        let mut rng = Lcg(seed);
        let mut nodes = Vec::new();
        for t in 0..table_count {
            let base = TABLES[rng.next(TABLES.len())];
            let id = match TABLES.get(t) {
                Some(name) => name.to_string(),
                None => format!("{base}_{t}"),
            };
            let mut cols: Vec<(&str, &str, bool)> = Vec::new();
            for _ in 0..(2 + rng.next(7)) {
                let c = COLS[rng.next(COLS.len())];
                if cols.iter().any(|x| x.0 == c) {
                    continue;
                }
                let pk = rng.next(6) == 0;
                cols.push((c, TYPES[rng.next(TYPES.len())], pk));
            }
            nodes.push(node(&id, &cols));
        }
        let mut st = state(nodes);
        // Sebagian saran dijadikan relasi virtual agar jalur "sudah terhubung" ikut teruji.
        let all = naive_suggest_relations(&st);
        for (i, s) in all.into_iter().enumerate() {
            if i % 5 == 0 {
                st.virtual_relations.push(s.relation);
            }
        }
        st
    }

    #[test]
    fn indexed_suggestions_match_naive_implementation() {
        for seed in 0..40u64 {
            let st = random_state(seed, 6 + (seed as usize % 30));
            assert!(!naive_suggest_relations(&st).is_empty(), "seed {seed}");
            assert_eq!(
                sorted_key(&suggest_relations(&st)),
                sorted_key(&naive_suggest_relations(&st)),
                "seed {seed}"
            );
        }
    }

    #[test]
    fn similarity_matches_naive_implementation() {
        let names = [
            "imei",
            "no_imei",
            "device_imei",
            "trackerImei",
            "IMEI",
            "sku",
            "skus",
            "sku_code",
            "uuid",
            "uuidx",
            "uuix",
            "email",
            "e_mail",
            "emails",
            "phone",
            "phone_no",
            "plat",
            "plate",
            "plates",
            "id",
            "ab",
            "abc",
            "serial_number",
            "serial_no",
            "kode_gudang",
            "gudang",
            "nama_gudang",
            "",
        ];
        for a in names {
            for b in names {
                assert_eq!(
                    column_similarity(a, b),
                    naive_column_similarity(a, b),
                    "{a} vs {b}"
                );
            }
        }
    }

    #[test]
    fn suggestion_scan_can_be_cancelled() {
        let st = random_state(7, 20);
        let cancel = AtomicBool::new(true);
        assert!(suggest_relations_data(&st.nodes, &st.virtual_relations, &cancel).is_none());
    }

    #[test]
    fn suggest_job_delivers_result_from_worker_thread() {
        let st = random_state(3, 20);
        let expected = suggest_relations(&st);
        let job = RelationSuggestJob::spawn(st.nodes.clone(), st.virtual_relations.clone(), || {});
        let started = std::time::Instant::now();
        let got = loop {
            if let Some(found) = job.poll() {
                break found;
            }
            assert!(started.elapsed().as_secs() < 30, "worker did not finish");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(got, expected);
    }

    #[test]
    fn bulk_add_skips_duplicates_and_self_links() {
        let rel = |c: &str, cc: &str, p: &str, pc: &str| VirtualRelation {
            child: c.into(),
            child_column: cc.into(),
            parent: p.into(),
            parent_column: pc.into(),
            origin: RelationOrigin::Inferred,
        };
        let mut st = state(Vec::new());
        st.virtual_relations.push(rel("a", "x", "b", "x"));
        let added = add_virtual_relations(
            &mut st,
            vec![
                rel("a", "x", "b", "x"),
                rel("a", "y", "b", "y"),
                rel("a", "y", "b", "y"),
                rel("a", "z", "a", "z"),
            ],
        );
        assert_eq!(added, 1);
        assert_eq!(st.virtual_relations.len(), 2);
    }

    /// Diagram besar harus selesai cepat; versi lama butuh puluhan detik di sini.
    #[test]
    fn large_diagram_scan_is_fast() {
        let mut nodes = Vec::new();
        for t in 0..600 {
            let names: Vec<String> = (0..25)
                .map(|c| match c {
                    0 => "id".to_string(),
                    1 => "tenant_ref".to_string(),
                    _ => format!("col{:04}{:04}", (t % 40) * 137, c * 253),
                })
                .collect();
            let cols: Vec<(&str, &str, bool)> = names
                .iter()
                .enumerate()
                .map(|(i, n)| (n.as_str(), "varchar(50)", i == 0))
                .collect();
            nodes.push(node(&format!("table_{t}"), &cols));
        }
        let st = state(nodes);
        let started = std::time::Instant::now();
        let found = suggest_relations(&st);
        assert!(!found.is_empty());
        assert!(
            started.elapsed().as_secs() < 20,
            "scan took {:?}",
            started.elapsed()
        );
    }
}
