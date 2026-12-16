//! Seleção múltipla nas listas de faixas e na fila. Guarda posições de linha (não
//! índices de faixa), para funcionar mesmo com faixas repetidas, como na fila.

use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    rows: BTreeSet<usize>,
    /// Ponto fixo para seleções com Shift.
    anchor: Option<usize>,
    /// Última linha tocada pelo clique ou pelas setas.
    cursor: Option<usize>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn contains(&self, row: usize) -> bool {
        self.rows.contains(&row)
    }

    /// Linhas selecionadas em ordem crescente (ordem de exibição).
    pub fn rows(&self) -> Vec<usize> {
        self.rows.iter().copied().collect()
    }

    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Clique simples: seleciona só esta linha.
    pub fn select_only(&mut self, row: usize) {
        self.rows.clear();
        self.rows.insert(row);
        self.anchor = Some(row);
        self.cursor = Some(row);
    }

    /// ⌘/Ctrl + clique: liga ou desliga a linha, mantendo as demais.
    pub fn toggle(&mut self, row: usize) {
        if !self.rows.remove(&row) {
            self.rows.insert(row);
        }
        self.anchor = Some(row);
        self.cursor = Some(row);
    }

    /// Shift + clique: seleciona o intervalo entre a âncora e a linha.
    pub fn extend_to(&mut self, row: usize) {
        let anchor = self.anchor.unwrap_or(row);
        let (a, b) = if anchor <= row { (anchor, row) } else { (row, anchor) };
        self.rows = (a..=b).collect();
        self.anchor = Some(anchor);
        self.cursor = Some(row);
    }

    pub fn select_all(&mut self, len: usize) {
        self.rows = (0..len).collect();
        if len == 0 {
            self.anchor = None;
            self.cursor = None;
        } else {
            self.anchor = Some(0);
            self.cursor = Some(len - 1);
        }
    }

    /// Substitui a seleção pelas linhas dadas (ex.: após mover itens).
    pub fn set(&mut self, rows: impl IntoIterator<Item = usize>) {
        self.rows = rows.into_iter().collect();
        self.anchor = self.rows.first().copied();
        self.cursor = self.rows.last().copied();
    }

    /// Setas: move o cursor `delta` linhas; com `extend` (Shift) estende a partir da âncora.
    /// Retorna a nova linha do cursor.
    pub fn step(&mut self, delta: isize, extend: bool, len: usize) -> Option<usize> {
        if len == 0 {
            return None;
        }
        let target = match self.cursor.filter(|&c| c < len) {
            Some(c) => (c as isize + delta).clamp(0, len as isize - 1) as usize,
            None if delta < 0 => len - 1,
            None => 0,
        };
        if extend && self.anchor.is_some_and(|a| a < len) {
            self.extend_to(target);
        } else {
            self.select_only(target);
        }
        Some(target)
    }

    /// Descarta linhas que não existem mais numa lista de tamanho `len`.
    pub fn retain_below(&mut self, len: usize) {
        if self.rows.last().is_some_and(|&r| r >= len) {
            self.rows.retain(|&r| r < len);
            self.anchor = self.anchor.filter(|&a| a < len);
            self.cursor = self.cursor.filter(|&c| c < len);
        }
    }

    /// Mantém selecionadas as mesmas faixas quando a lista muda (reordenação, remoção).
    /// `old` e `new` são os índices de faixa de cada linha.
    pub fn remap(&mut self, old: &[usize], new: &[usize]) {
        let tracks: BTreeSet<usize> = self.rows.iter().filter_map(|&r| old.get(r).copied()).collect();
        let find = |row: Option<usize>| {
            let track = old.get(row?)?;
            new.iter().position(|t| t == track)
        };
        let (anchor, cursor) = (find(self.anchor), find(self.cursor));
        self.rows = new.iter().enumerate().filter(|(_, t)| tracks.contains(t)).map(|(i, _)| i).collect();
        self.anchor = anchor;
        self.cursor = cursor;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_toggle_and_shift_range() {
        let mut s = Selection::default();
        s.select_only(3);
        assert_eq!(s.rows(), vec![3]);
        s.toggle(5);
        s.toggle(1);
        assert_eq!(s.rows(), vec![1, 3, 5]);
        s.toggle(3);
        assert_eq!(s.rows(), vec![1, 5]);
        // A âncora fica na última linha alternada (3): Shift até 5 seleciona 3..=5.
        s.extend_to(5);
        assert_eq!(s.rows(), vec![3, 4, 5]);
        // Shift de novo, para cima da âncora, substitui o intervalo.
        s.extend_to(1);
        assert_eq!(s.rows(), vec![1, 2, 3]);
        s.select_only(7);
        assert_eq!(s.rows(), vec![7]);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn shift_without_anchor_selects_single_row() {
        let mut s = Selection::default();
        s.extend_to(2);
        assert_eq!(s.rows(), vec![2]);
    }

    #[test]
    fn select_all_and_clear() {
        let mut s = Selection::default();
        s.select_all(4);
        assert_eq!(s.rows(), vec![0, 1, 2, 3]);
        s.clear();
        assert!(s.is_empty());
        s.select_all(0);
        assert!(s.is_empty());
    }

    #[test]
    fn arrows_move_and_extend() {
        let mut s = Selection::default();
        assert_eq!(s.step(1, false, 5), Some(0));
        assert_eq!(s.step(1, false, 5), Some(1));
        assert_eq!(s.rows(), vec![1]);
        assert_eq!(s.step(1, true, 5), Some(2));
        assert_eq!(s.step(1, true, 5), Some(3));
        assert_eq!(s.rows(), vec![1, 2, 3]);
        assert_eq!(s.step(-1, true, 5), Some(2));
        assert_eq!(s.rows(), vec![1, 2]);
        assert_eq!(s.step(10, false, 5), Some(4));
        assert_eq!(s.rows(), vec![4]);
        let mut empty = Selection::default();
        assert_eq!(empty.step(-1, false, 5), Some(4));
        assert_eq!(empty.step(1, false, 0), None);
    }

    #[test]
    fn remap_follows_tracks() {
        let mut s = Selection::default();
        s.set([1, 3]);
        // Faixas 11 e 13 selecionadas; a lista é reordenada e perde a 13.
        s.remap(&[10, 11, 12, 13], &[11, 12, 10]);
        assert_eq!(s.rows(), vec![0]);
        assert_eq!(s.cursor(), None);
    }

    #[test]
    fn retain_below_drops_stale_rows() {
        let mut s = Selection::default();
        s.set([0, 2, 5]);
        s.retain_below(3);
        assert_eq!(s.rows(), vec![0, 2]);
    }
}
