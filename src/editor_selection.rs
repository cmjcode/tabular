//! Lightweight multi-selection abstraction independent of lapce-core.
//! Provides a minimal API used by the editor for multi-caret typing and backspace.

use eframe::egui::text::CCursor;
use eframe::egui::text_selection::text_cursor_state::{ccursor_next_word, ccursor_previous_word};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelRegion {
    pub anchor: usize,
    pub head: usize,
}

impl SelRegion {
    pub fn new(anchor: usize, head: usize, _placeholder: Option<()>) -> Self {
        Self { anchor, head }
    }
    #[inline]
    pub fn min(&self) -> usize {
        self.anchor.min(self.head)
    }
    #[inline]
    pub fn max(&self) -> usize {
        self.anchor.max(self.head)
    }
}

#[derive(Debug, Clone)]
pub struct MultiSelection {
    /// Source of truth for multi-range selection (ordered, non-overlapping preferred but not enforced)
    regions: Vec<SelRegion>,
    version: u64,
}

impl Default for MultiSelection {
    fn default() -> Self {
        Self::new()
    }
}

impl MultiSelection {
    pub fn new() -> Self {
        Self {
            regions: Vec::new(),
            version: 0,
        }
    }
    pub fn clear(&mut self) {
        self.regions.clear();
        self.bump_version();
    }
    pub fn ensure_primary(&mut self, pos: usize) {
        if self.regions.is_empty() {
            self.regions.push(SelRegion::new(pos, pos, None));
            self.bump_version();
        }
    }
    pub fn add_collapsed(&mut self, pos: usize) {
        self.regions.push(SelRegion::new(pos, pos, None));
        sort_and_dedup(&mut self.regions);
        self.bump_version();
    }
    pub fn collapse_all(&mut self) {
        let regs = self.regions.clone();
        let mut out: Vec<SelRegion> = Vec::with_capacity(regs.len());
        for r in regs {
            let p = r.min();
            out.push(SelRegion::new(p, p, None));
        }
        sort_and_dedup(&mut out);
        self.regions = out;
        self.bump_version();
    }
    /// Replace current regions while keeping provided order (deduped by position).
    pub fn replace_regions_preserving_order(&mut self, mut regions: Vec<SelRegion>) {
        sort_and_dedup(&mut regions);
        self.regions = regions;
        self.bump_version();
    }
    /// Rebuild with collapsed carets ensuring the requested primary stays first.
    pub fn rebuild_collapsed_with_primary(&mut self, primary: usize, rest: &[usize]) {
        log::debug!(
            "[multi selection] rebuild primary={} rest={:?}",
            primary,
            rest
        );
        let mut regions: Vec<SelRegion> = Vec::with_capacity(1 + rest.len());
        regions.push(SelRegion::new(primary, primary, None));
        let mut last_inserted = Some(primary);
        for &pos in rest {
            if Some(pos) == last_inserted || pos == primary {
                continue;
            }
            regions.push(SelRegion::new(pos, pos, None));
            last_inserted = Some(pos);
        }
        self.regions = regions;
        log::debug!("[multi selection] rebuilt regions={:?}", self.regions);
        self.bump_version();
    }
    pub fn apply_simple_insert(&mut self, at: usize, len: usize) {
        let regs = self.regions.clone();
        let mut out: Vec<SelRegion> = Vec::with_capacity(regs.len());
        for r in regs {
            let mut a = r.min();
            let mut h = r.max();
            if h >= at {
                h += len;
            }
            if a >= at {
                a += len;
            }
            out.push(SelRegion::new(a, h, None));
        }
        sort_and_dedup(&mut out);
        self.regions = out;
        self.bump_version();
    }
    pub fn apply_simple_delete(&mut self, at: usize, del_len: usize) {
        let end = at + del_len;
        let regs = self.regions.clone();
        let mut out: Vec<SelRegion> = Vec::with_capacity(regs.len());
        for r in regs {
            let mut a = r.min();
            let mut h = r.max();
            if h >= at && h < end {
                h = at;
            }
            if a >= at && a < end {
                a = at;
            }
            if h >= end {
                h -= del_len;
            }
            if a >= end {
                a -= del_len;
            }
            out.push(SelRegion::new(a, h, None));
        }
        sort_and_dedup(&mut out);
        self.regions = out;
        self.bump_version();
    }
    /// Return a Vec of (anchor, head) sorted & deduped by the min position.
    pub fn ranges(&self) -> Vec<(usize, usize)> {
        let mut v: Vec<(usize, usize)> = self.regions.iter().map(|r| (r.min(), r.max())).collect();
        v.sort_unstable();
        v.dedup();
        v
    }
    /// Return collapsed caret positions (head) deduped & sorted.
    pub fn caret_positions(&self) -> Vec<usize> {
        let mut v: Vec<usize> = self.regions.iter().map(|r| r.max()).collect();
        v.sort_unstable();
        v.dedup();
        v
    }
    /// Returns true when at least one selection spans more than a caret.
    pub fn has_expanded_ranges(&self) -> bool {
        self.regions.iter().any(|r| r.anchor != r.head)
    }
    /// Move all carets one grapheme to the left (collapses selections first).
    pub fn move_left(&mut self, text: &str) {
        if self.regions.is_empty() {
            return;
        }
        let mut updated: Vec<SelRegion> = Vec::with_capacity(self.regions.len());
        for r in &self.regions {
            let anchor = r.anchor.min(text.len());
            let head = r.head.min(text.len());
            let collapsed = anchor == head;
            let target = if collapsed {
                prev_grapheme_boundary(text, head)
            } else {
                anchor.min(head)
            };
            updated.push(SelRegion::new(target, target, None));
        }
        sort_and_dedup(&mut updated);
        self.regions = updated;
        self.bump_version();
    }
    /// Move all carets one grapheme to the right (collapses selections first).
    pub fn move_right(&mut self, text: &str) {
        if self.regions.is_empty() {
            return;
        }
        let len = text.len();
        let mut updated: Vec<SelRegion> = Vec::with_capacity(self.regions.len());
        for r in &self.regions {
            let anchor = r.anchor.min(len);
            let head = r.head.min(len);
            let collapsed = anchor == head;
            let target = if collapsed {
                next_grapheme_boundary(text, head)
            } else {
                anchor.max(head)
            };
            updated.push(SelRegion::new(target, target, None));
        }
        sort_and_dedup(&mut updated);
        self.regions = updated;
        self.bump_version();
    }
    /// Move all carets one line up, clamping to the available column on the target line.
    pub fn move_up(&mut self, text: &str) {
        if self.regions.is_empty() {
            return;
        }
        let len = text.len();
        let mut updated: Vec<SelRegion> = Vec::with_capacity(self.regions.len());
        for r in &self.regions {
            let head = r.head.min(len);
            let current_start = line_start(text, head);
            let current_column = column_at(text, current_start, head);
            if let Some(prev_start) = previous_line_start(text, current_start) {
                let prev_end = line_end(text, prev_start);
                let prev_len = text[prev_start..prev_end].chars().count();
                let target_column = current_column.min(prev_len);
                let target = column_to_byte(text, prev_start, prev_end, target_column);
                updated.push(SelRegion::new(target, target, None));
            } else {
                // Already on first line; keep caret where it is
                updated.push(SelRegion::new(head, head, None));
            }
        }
        sort_and_dedup(&mut updated);
        self.regions = updated;
        self.bump_version();
    }
    /// Move all carets one line down, clamping to the available column on the target line.
    pub fn move_down(&mut self, text: &str) {
        if self.regions.is_empty() {
            return;
        }
        let len = text.len();
        let mut updated: Vec<SelRegion> = Vec::with_capacity(self.regions.len());
        for r in &self.regions {
            let head = r.head.min(len);
            let current_start = line_start(text, head);
            let current_end = line_end(text, head);
            let current_column = column_at(text, current_start, head);
            if current_end >= len {
                // Last line; keep caret where it is
                updated.push(SelRegion::new(head, head, None));
            } else {
                // Skip the newline (if present) to reach the next line start
                let mut next_start = current_end;
                if next_start < len && text.as_bytes()[next_start] == b'\n' {
                    next_start += 1;
                }
                if next_start > len {
                    next_start = len;
                }
                if next_start >= len {
                    updated.push(SelRegion::new(len, len, None));
                } else {
                    let next_end = line_end(text, next_start);
                    let next_len = text[next_start..next_end].chars().count();
                    let target_column = current_column.min(next_len);
                    let target = column_to_byte(text, next_start, next_end, target_column);
                    updated.push(SelRegion::new(target, target, None));
                }
            }
        }
        sort_and_dedup(&mut updated);
        self.regions = updated;
        self.bump_version();
    }
    /// Move all carets to the start of their current lines.
    pub fn move_line_start(&mut self, text: &str) {
        if self.regions.is_empty() {
            return;
        }
        let len = text.len();
        let mut updated: Vec<SelRegion> = Vec::with_capacity(self.regions.len());
        for r in &self.regions {
            let head = r.head.min(len);
            let target = line_start(text, head);
            updated.push(SelRegion::new(target, target, None));
        }
        sort_and_dedup(&mut updated);
        self.regions = updated;
        self.bump_version();
    }
    /// Move all carets to the end of their current lines (before the newline if present).
    pub fn move_line_end(&mut self, text: &str) {
        if self.regions.is_empty() {
            return;
        }
        let len = text.len();
        let mut updated: Vec<SelRegion> = Vec::with_capacity(self.regions.len());
        for r in &self.regions {
            let head = r.head.min(len);
            let mut target = line_end(text, head);
            if target > len {
                target = len;
            }
            updated.push(SelRegion::new(target, target, None));
        }
        sort_and_dedup(&mut updated);
        self.regions = updated;
        self.bump_version();
    }
    /// Extend each region's head toward the start of the grapheme to the left while keeping anchors.
    pub fn extend_left(&mut self, text: &str) {
        if self.regions.is_empty() {
            return;
        }
        let len = text.len();
        let mut updated: Vec<SelRegion> = Vec::with_capacity(self.regions.len());
        for r in &self.regions {
            let anchor = r.anchor.min(len);
            let head = r.head.min(len);
            let target = prev_grapheme_boundary(text, head);
            updated.push(SelRegion::new(anchor, target, None));
        }
        sort_and_dedup(&mut updated);
        self.regions = updated;
        self.bump_version();
    }
    /// Extend each region's head toward the next grapheme on the right while keeping anchors.
    pub fn extend_right(&mut self, text: &str) {
        if self.regions.is_empty() {
            return;
        }
        let len = text.len();
        let mut updated: Vec<SelRegion> = Vec::with_capacity(self.regions.len());
        for r in &self.regions {
            let anchor = r.anchor.min(len);
            let head = r.head.min(len);
            let target = next_grapheme_boundary(text, head);
            updated.push(SelRegion::new(anchor, target, None));
        }
        sort_and_dedup(&mut updated);
        self.regions = updated;
        self.bump_version();
    }
    /// Extend each region's head one line up, preserving anchors.
    pub fn extend_up(&mut self, text: &str) {
        if self.regions.is_empty() {
            return;
        }
        let len = text.len();
        let mut updated: Vec<SelRegion> = Vec::with_capacity(self.regions.len());
        for r in &self.regions {
            let anchor = r.anchor.min(len);
            let head = r.head.min(len);
            let current_start = line_start(text, head);
            let current_column = column_at(text, current_start, head);
            if let Some(prev_start) = previous_line_start(text, current_start) {
                let prev_end = line_end(text, prev_start);
                let prev_len = text[prev_start..prev_end].chars().count();
                let target_column = current_column.min(prev_len);
                let target = column_to_byte(text, prev_start, prev_end, target_column);
                updated.push(SelRegion::new(anchor, target, None));
            } else {
                let target = current_start;
                updated.push(SelRegion::new(anchor, target, None));
            }
        }
        sort_and_dedup(&mut updated);
        self.regions = updated;
        self.bump_version();
    }
    /// Extend each region's head one line down, preserving anchors.
    pub fn extend_down(&mut self, text: &str) {
        if self.regions.is_empty() {
            return;
        }
        let len = text.len();
        let mut updated: Vec<SelRegion> = Vec::with_capacity(self.regions.len());
        for r in &self.regions {
            let anchor = r.anchor.min(len);
            let head = r.head.min(len);
            let current_start = line_start(text, head);
            let current_end = line_end(text, head);
            let current_column = column_at(text, current_start, head);
            if current_end >= len {
                updated.push(SelRegion::new(anchor, len, None));
            } else {
                let mut next_start = current_end;
                if next_start < len && text.as_bytes()[next_start] == b'\n' {
                    next_start += 1;
                }
                if next_start > len {
                    next_start = len;
                }
                if next_start >= len {
                    updated.push(SelRegion::new(anchor, len, None));
                } else {
                    let next_end = line_end(text, next_start);
                    let next_len = text[next_start..next_end].chars().count();
                    let target_column = current_column.min(next_len);
                    let target = column_to_byte(text, next_start, next_end, target_column);
                    updated.push(SelRegion::new(anchor, target, None));
                }
            }
        }
        sort_and_dedup(&mut updated);
        self.regions = updated;
        self.bump_version();
    }
    /// Extend each caret selection towards the start of the line while preserving anchors.
    pub fn extend_line_start(&mut self, text: &str) {
        if self.regions.is_empty() {
            return;
        }
        let len = text.len();
        for r in &mut self.regions {
            let head = r.head.min(len);
            let target = line_start(text, head);
            r.head = target;
        }
        sort_and_dedup(&mut self.regions);
        self.bump_version();
    }
    /// Extend each caret selection towards the end of the line while preserving anchors.
    pub fn extend_line_end(&mut self, text: &str) {
        if self.regions.is_empty() {
            return;
        }
        let len = text.len();
        for r in &mut self.regions {
            let head = r.head.min(len);
            let mut target = line_end(text, head);
            if target > len {
                target = len;
            }
            r.head = target;
        }
        sort_and_dedup(&mut self.regions);
        self.bump_version();
    }
    /// Pindahkan semua caret ke batas kata sebelumnya (Option+Left / Ctrl+Left).
    pub fn move_word_left(&mut self, text: &str) {
        self.move_heads(text, false, prev_word_boundary);
    }
    /// Pindahkan semua caret ke batas kata berikutnya (Option+Right / Ctrl+Right).
    pub fn move_word_right(&mut self, text: &str) {
        self.move_heads(text, false, next_word_boundary);
    }
    /// Perluas semua seleksi ke batas kata sebelumnya, anchor tetap.
    pub fn extend_word_left(&mut self, text: &str) {
        self.move_heads(text, true, prev_word_boundary);
    }
    /// Perluas semua seleksi ke batas kata berikutnya, anchor tetap.
    pub fn extend_word_right(&mut self, text: &str) {
        self.move_heads(text, true, next_word_boundary);
    }
    fn move_heads(&mut self, text: &str, extend: bool, target: fn(&str, usize) -> usize) {
        if self.regions.is_empty() {
            return;
        }
        let len = text.len();
        for r in &mut self.regions {
            r.head = target(text, r.head.min(len));
            r.anchor = if extend { r.anchor.min(len) } else { r.head };
        }
        sort_and_dedup(&mut self.regions);
        merge_overlapping(&mut self.regions);
        self.bump_version();
    }
    /// Apply same inserted text at each collapsed caret (multi-cursor typing).
    /// Assumes all carets are collapsed. Processes from right to left to avoid shifting earlier indices.
    pub fn apply_insert_text(&mut self, text: &mut String, insert: &str) {
        if insert.is_empty() {
            return;
        }
        let before_len = text.len();
        let insert_dbg = insert.escape_debug().to_string();
        let len = insert.len();
        let positions = self.caret_positions();
        log::debug!(
            "[multi] apply_insert_text start positions={:?} insert='{}' len={} text_len_before={}",
            positions,
            insert_dbg,
            len,
            before_len
        );
        // process descending
        for &pos in positions.iter().rev() {
            if pos <= text.len() {
                text.insert_str(pos, insert);
            }
        }
        // Update caret positions
        for &pos in &positions {
            self.apply_simple_insert(pos, len);
        }
        let after_len = text.len();
        let caret_positions_after = self.caret_positions();
        log::debug!(
            "[multi] apply_insert_text done text_len_after={} delta={} positions_after={:?}",
            after_len,
            after_len.saturating_sub(before_len),
            caret_positions_after
        );
    }

    /// Apply inserted text to all carets EXCEPT the given primary_pos.
    /// Use this when the primary insertion was already performed by the widget,
    /// so we only need to mirror it to the other carets.
    pub fn apply_insert_text_others(
        &mut self,
        text: &mut String,
        insert: &str,
        primary_pos: usize,
    ) {
        if insert.is_empty() || self.regions.is_empty() {
            return;
        }

        let before_len = text.len();
        let insert_dbg = insert.escape_debug().to_string();
        let len = insert.len();
        let mut positions = self.caret_positions();
        // Remove the primary position so we don't double-insert at the main caret
        positions.retain(|&p| p != primary_pos);

        if positions.is_empty() {
            return;
        }

        log::debug!(
            "[multi] apply_insert_text_others positions={:?} insert='{}' len={} text_len_before={}",
            positions,
            insert_dbg,
            len,
            before_len
        );

        for &pos in positions.iter().rev() {
            if pos <= text.len() {
                text.insert_str(pos, insert);
            }
        }
        // Update caret/selection positions for each mirrored insertion
        for &pos in &positions {
            self.apply_simple_insert(pos, len);
        }

        let after_len = text.len();
        let caret_positions_after = self.caret_positions();
        log::debug!(
            "[multi] apply_insert_text_others done text_len_after={} delta={} positions_after={:?}",
            after_len,
            after_len.saturating_sub(before_len),
            caret_positions_after
        );
    }

    /// Insert distinct strings at each collapsed caret (processed from right to left).
    pub fn apply_insert_segments(&mut self, text: &mut String, inserts: &[String]) {
        if inserts.is_empty() || self.regions.is_empty() {
            return;
        }
        if inserts.len() != self.regions.len() {
            return;
        }
        if self.regions.iter().any(|r| r.anchor != r.head) {
            self.apply_replace_segments(text, inserts);
            return;
        }

        let original_len = text.len();
        let mut items: Vec<(usize, &String)> = self
            .regions
            .iter()
            .zip(inserts.iter())
            .filter(|(_, seg)| !seg.is_empty())
            .map(|(region, seg)| (region.max().min(text.len()), seg))
            .collect();

        if items.is_empty() {
            return;
        }

        items.sort_by_key(|(pos, _)| *pos);
        for (pos, seg) in items.into_iter().rev() {
            if pos <= text.len() {
                text.insert_str(pos, seg);
                self.apply_simple_insert(pos, seg.len());
            }
        }
        let after_len = text.len();
        let caret_positions_after = self.caret_positions();
        log::debug!(
            "[multi] apply_insert_segments text_len_before={} text_len_after={} delta={} positions_after={:?}",
            original_len,
            after_len,
            after_len.saturating_sub(original_len),
            caret_positions_after
        );
    }
    /// Apply backspace (delete one char to the left) for each collapsed caret.
    pub fn apply_backspace(&mut self, text: &mut String) {
        let before_len = text.len();
        let mut positions = self.caret_positions();
        positions.sort_unstable();
        log::debug!(
            "[multi] apply_backspace start positions={:?} text_len_before={}",
            positions,
            before_len
        );
        let mut performed: Vec<(usize, usize)> = Vec::new(); // (start,len)
        for &pos in positions.iter().rev() {
            if pos == 0 {
                continue;
            }
            let del_start = pos - 1;
            if del_start < text.len() {
                // Remove single char (could be part of multi-byte; assume ASCII for now – future: use char boundary)
                // Ensure char boundary
                let mut real_start = del_start;
                while !text.is_char_boundary(real_start) && real_start > 0 {
                    real_start -= 1;
                }
                let mut real_end = pos;
                while real_end < text.len() && !text.is_char_boundary(real_end) {
                    real_end += 1;
                }
                let removed_dbg = text[real_start..real_end].escape_debug().to_string();
                log::debug!(
                    "[multi] apply_backspace removing '{}' at {}..{}",
                    removed_dbg,
                    real_start,
                    real_end
                );
                text.replace_range(real_start..real_end, "");
                performed.push((real_start, real_end - real_start));
            }
        }
        // Apply selection updates from last deletion to first to avoid double shifting logic.
        performed.sort_by_key(|(s, _)| *s);
        log::debug!("[multi] apply_backspace deletions={:?}", performed);
        for &(start, len) in performed.iter().rev() {
            self.apply_simple_delete(start, len);
        }
        let after_len = text.len();
        let caret_positions_after = self.caret_positions();
        log::debug!(
            "[multi] apply_backspace done text_len_after={} delta={} positions_after={:?}",
            after_len,
            before_len.saturating_sub(after_len),
            caret_positions_after
        );
    }

    /// Apply forward delete (Delete key) at each caret.
    pub fn apply_delete_forward(&mut self, text: &mut String) {
        if self.regions.is_empty() {
            return;
        }
        let before_len = text.len();
        let mut positions = self.caret_positions();
        positions.sort_unstable();
        log::debug!(
            "[multi] apply_delete_forward start positions={:?} text_len_before={}",
            positions,
            before_len
        );
        let mut performed: Vec<(usize, usize)> = Vec::new();
        for &pos in positions.iter().rev() {
            if pos >= text.len() {
                continue;
            }
            let end = next_grapheme_boundary(text, pos);
            if end > pos {
                let removed_dbg = text[pos..end].escape_debug().to_string();
                log::debug!(
                    "[multi] apply_delete_forward removing '{}' at {}..{}",
                    removed_dbg,
                    pos,
                    end
                );
                text.replace_range(pos..end, "");
                performed.push((pos, end - pos));
            }
        }
        performed.sort_by_key(|(s, _)| *s);
        for &(start, len) in performed.iter().rev() {
            self.apply_simple_delete(start, len);
        }
        let after_len = text.len();
        let caret_positions_after = self.caret_positions();
        log::debug!(
            "[multi] apply_delete_forward done text_len_after={} delta={} positions_after={:?}",
            after_len,
            before_len.saturating_sub(after_len),
            caret_positions_after
        );
    }

    /// Replace every expanded selection with the same replacement string.
    /// Passing an empty replacement behaves like multi-range deletion.
    pub fn apply_replace_selected(&mut self, text: &mut String, replacement: &str) {
        let mut ranges: Vec<(usize, usize)> = self
            .regions
            .iter()
            .map(|r| (r.min(), r.max()))
            .filter(|(s, e)| s < e)
            .collect();
        if ranges.is_empty() {
            return;
        }
        ranges.sort_unstable();
        let mut replaced: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
        for &(start, end) in ranges.iter().rev() {
            if end > text.len() || start >= end {
                continue;
            }
            let removed_dbg = text[start..end].escape_debug().to_string();
            log::debug!(
                "[multi] apply_replace_selected {}..{} removing '{}' -> inserting '{}'",
                start,
                end,
                removed_dbg,
                replacement.escape_debug()
            );
            text.replace_range(start..end, replacement);
            replaced.push((start, end));
        }
        let repl_len = replacement.len();
        for (start, end) in replaced.into_iter().rev() {
            let del_len = end - start;
            self.apply_simple_delete(start, del_len);
            if repl_len > 0 {
                self.apply_simple_insert(start, repl_len);
            }
        }
        if repl_len == 0 {
            self.collapse_all();
        } else {
            self.bump_version();
        }
    }

    /// Replace each region with the corresponding string from `replacements`.
    /// The number of replacements must match the number of regions.
    pub fn apply_replace_segments(&mut self, text: &mut String, replacements: &[String]) {
        if replacements.is_empty() || self.regions.is_empty() {
            return;
        }
        if replacements.len() != self.regions.len() {
            return;
        }

        let mut items: Vec<(usize, usize, &String)> = self
            .regions
            .iter()
            .zip(replacements.iter())
            .map(|(region, repl)| (region.min(), region.max(), repl))
            .collect();
        items.sort_by_key(|(start, _, _)| *start);

        for (start, end, repl) in items.iter().rev() {
            let s = (*start).min(text.len());
            let e = (*end).min(text.len());
            text.replace_range(s..e, repl.as_str());
        }

        let mut updated: Vec<SelRegion> = Vec::with_capacity(items.len());
        for (start, _, repl) in items {
            let s = start.min(text.len());
            let head = (s.saturating_add(repl.len())).min(text.len());
            updated.push(SelRegion::new(s, head, None));
        }
        sort_and_dedup(&mut updated);
        self.regions = updated;
        self.bump_version();
    }

    /// Simple helpers keeping compatibility with previous API surface
    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }
    pub fn len(&self) -> usize {
        self.regions.len()
    }
    pub fn regions(&self) -> &[SelRegion] {
        &self.regions
    }

    /// No-op in egui-only mode (kept for compatibility)
    pub fn resync(&mut self) {}

    /// Get the primary region's (anchor, head) as (min, max). Returns None if empty.
    pub fn primary_range(&self) -> Option<(usize, usize)> {
        self.regions.first().map(|r| (r.min(), r.max()))
    }

    /// Set the primary region's (anchor, head). If empty, creates it.
    pub fn set_primary_range(&mut self, anchor: usize, head: usize) {
        if self.regions.is_empty() {
            self.regions.push(SelRegion::new(anchor, head, None));
        } else {
            self.regions[0] = SelRegion::new(anchor, head, None);
        }
        sort_and_dedup(&mut self.regions);
        self.bump_version();
    }

    /// Find next occurrence of the given text starting from the specified position.
    /// Returns Some((start, end)) if found, None otherwise.
    pub fn find_next_occurrence(
        text: &str,
        search: &str,
        from_pos: usize,
    ) -> Option<(usize, usize)> {
        if search.is_empty() {
            return None;
        }

        // Search from from_pos to end
        if let Some(idx) = text[from_pos..].find(search) {
            let start = from_pos + idx;
            let end = start + search.len();
            return Some((start, end));
        }

        // Wrap around: search from beginning to from_pos
        if let Some(idx) = text[..from_pos].find(search) {
            let start = idx;
            let end = start + search.len();
            return Some((start, end));
        }

        None
    }

    /// Add a new selection region for the next occurrence of the currently selected text.
    /// This is the core logic for CMD+D / CTRL+D functionality.
    /// Returns true if a new occurrence was found and added.
    pub fn add_next_occurrence(&mut self, text: &str, selected_text: &str) -> bool {
        if selected_text.is_empty() {
            return false;
        }

        // Get the position to search from (after the last selection in sorted order)
        // We need to search from the END of the last region
        let search_from = if let Some(last) = self.regions.iter().max_by_key(|r| r.max()) {
            last.max()
        } else {
            0
        };

        log::debug!(
            "🔍 Searching for '{}' from position {}",
            selected_text,
            search_from
        );

        // Find next occurrence
        if let Some((start, end)) = Self::find_next_occurrence(text, selected_text, search_from) {
            log::debug!("   Found at {}..{}", start, end);

            // Check if this range is already in our regions to avoid duplicates
            let already_exists = self
                .regions
                .iter()
                .any(|r| r.min() == start && r.max() == end);

            if !already_exists {
                log::debug!("   Adding new region {}..{}", start, end);
                self.regions.push(SelRegion::new(start, end, None));
                // Keep regions sorted by position for consistent behavior
                self.regions.sort_by_key(|r| r.min());
                self.bump_version();
                return true;
            } else {
                log::debug!("   Already exists, wrapping around to find next");
                // If we found the same position, try searching from beginning to find next
                // This handles the wrap-around case where we've circled back
                return false;
            }
        }

        log::debug!("   No more occurrences found");
        false
    }

    /// Get all selected text ranges as a vector of (start, end, is_primary) tuples.
    /// The first region is marked as primary.
    pub fn get_all_ranges_with_primary(&self) -> Vec<(usize, usize, bool)> {
        self.regions
            .iter()
            .enumerate()
            .map(|(i, r)| (r.min(), r.max(), i == 0))
            .collect()
    }
}

impl MultiSelection {
    #[inline]
    pub fn version(&self) -> u64 {
        self.version
    }

    #[inline]
    fn bump_version(&mut self) {
        self.version = self.version.wrapping_add(1);
    }
}

fn sort_and_dedup(regions: &mut Vec<SelRegion>) {
    regions.sort_by_key(|r| (r.min(), r.max()));
    regions.dedup();
}

/// Gabungkan region terurut yang saling tumpang tindih (mis. dua caret dalam satu
/// kata), supaya edit multi-range tidak menghapus rentang yang sama dua kali.
fn merge_overlapping(regions: &mut Vec<SelRegion>) {
    regions.dedup_by(|next, prev| {
        if next.min() >= prev.max() {
            return false;
        }
        let (start, end) = (prev.min(), prev.max().max(next.max()));
        *prev = if prev.head < prev.anchor {
            SelRegion::new(end, start, None)
        } else {
            SelRegion::new(start, end, None)
        };
        true
    });
}

/// Batas kata berikutnya, memakai aturan egui agar sama dengan caret tunggal.
/// Cukup memindai dari awal baris: newline selalu menjadi batas kata.
fn next_word_boundary(text: &str, pos: usize) -> usize {
    let start = line_start(text, pos);
    let tail = &text[start..];
    let column = text[start..pos].chars().count();
    let target = ccursor_next_word(tail, CCursor::new(column)).index.0;
    start + char_to_byte(tail, target)
}

/// Batas kata sebelumnya. Jendela dimulai dari baris sebelumnya karena di awal
/// baris caret melompat ke kata terakhir baris itu.
fn prev_word_boundary(text: &str, pos: usize) -> usize {
    let current = line_start(text, pos);
    let start = previous_line_start(text, current).unwrap_or(current);
    let window = &text[start..line_end(text, pos)];
    let column = text[start..pos].chars().count();
    let target = ccursor_previous_word(window, CCursor::new(column)).index.0;
    start + char_to_byte(window, target)
}

fn char_to_byte(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map_or(text.len(), |(b, _)| b)
}

fn line_start(text: &str, pos: usize) -> usize {
    let bytes = text.as_bytes();
    let mut idx = pos.min(bytes.len());
    while idx > 0 && bytes[idx - 1] != b'\n' {
        idx -= 1;
    }
    idx
}

fn line_end(text: &str, pos: usize) -> usize {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut idx = pos.min(len);
    while idx < len && bytes[idx] != b'\n' {
        idx += 1;
    }
    idx
}

fn previous_line_start(text: &str, current_start: usize) -> Option<usize> {
    if current_start == 0 {
        return None;
    }
    let prev_end = current_start.saturating_sub(1);
    Some(line_start(text, prev_end))
}

fn column_at(text: &str, line_start: usize, pos: usize) -> usize {
    let clamp = pos.min(text.len());
    let slice = &text[line_start..clamp];
    slice.chars().take_while(|&ch| ch != '\n').count()
}

fn column_to_byte(text: &str, line_start: usize, line_end: usize, column: usize) -> usize {
    let slice = &text[line_start..line_end];
    for (idx, (offset, _)) in slice.char_indices().enumerate() {
        if idx == column {
            return line_start + offset;
        }
    }
    line_end
}

fn prev_grapheme_boundary(text: &str, pos: usize) -> usize {
    if pos == 0 {
        return 0;
    }
    let clamp = pos.min(text.len());
    let mut prev = 0usize;
    for (idx, _) in text.grapheme_indices(true) {
        if idx >= clamp {
            break;
        }
        prev = idx;
    }
    prev
}

fn next_grapheme_boundary(text: &str, pos: usize) -> usize {
    let len = text.len();
    if pos >= len {
        return len;
    }
    let clamp = pos.min(len);
    for (idx, _) in text.grapheme_indices(true) {
        if idx > clamp {
            return idx;
        }
    }
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    fn carets(positions: &[usize]) -> MultiSelection {
        let mut sel = MultiSelection::new();
        for &p in positions {
            sel.add_collapsed(p);
        }
        sel
    }

    fn pairs(sel: &MultiSelection) -> Vec<(usize, usize)> {
        sel.regions().iter().map(|r| (r.anchor, r.head)).collect()
    }

    #[test]
    fn extend_word_moves_every_caret_and_back() {
        let text = "foo bar\nbaz qux";
        let mut sel = carets(&[0, 8]);
        sel.extend_word_right(text);
        assert_eq!(pairs(&sel), [(0, 3), (8, 11)]);
        sel.extend_word_right(text);
        assert_eq!(pairs(&sel), [(0, 7), (8, 15)]);
        sel.extend_word_left(text);
        assert_eq!(pairs(&sel), [(0, 4), (8, 12)]);

        let mut sel = carets(&[7, 15]);
        sel.extend_word_left(text);
        assert_eq!(pairs(&sel), [(7, 4), (15, 12)]);
    }

    #[test]
    fn move_word_collapses_every_caret() {
        let text = "foo bar\nbaz qux";
        let mut sel = carets(&[0, 8]);
        sel.move_word_right(text);
        assert_eq!(pairs(&sel), [(3, 3), (11, 11)]);
        sel.move_word_left(text);
        assert_eq!(pairs(&sel), [(0, 0), (8, 8)]);
    }

    #[test]
    fn extend_word_merges_carets_in_the_same_word() {
        let mut text = String::from("foobar baz");
        let mut sel = carets(&[1, 3]);
        sel.extend_word_right(&text);
        assert_eq!(pairs(&sel), [(1, 6)]);
        sel.apply_replace_selected(&mut text, "");
        assert_eq!(text, "f baz");
    }

    /// Pemindaian per jendela harus identik dengan hasil egui atas seluruh teks.
    #[test]
    fn word_boundaries_match_egui_on_whole_text() {
        let text = "SELECT a.b_c, 'é 👍🏽'\r\n\n  FROM t1\n\n\nWHERE x >= 10;\n";
        for (ci, (b, _)) in text.char_indices().enumerate() {
            let next = ccursor_next_word(text, CCursor::new(ci)).index.0;
            let prev = ccursor_previous_word(text, CCursor::new(ci)).index.0;
            assert_eq!(
                next_word_boundary(text, b),
                char_to_byte(text, next),
                "next {b}"
            );
            assert_eq!(
                prev_word_boundary(text, b),
                char_to_byte(text, prev),
                "prev {b}"
            );
        }
    }
}
