//! Fila de reprodução: ordem, embaralhamento e repetição.

use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    pub fn cycle(self) -> Self {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }
}

/// Itens são índices de faixas na biblioteca.
#[derive(Default, Clone, Debug)]
pub struct Queue {
    pub items: Vec<usize>,
    pub pos: Option<usize>,
    pub shuffle: bool,
    pub repeat: Repeat,
    /// Ordem original (antes do embaralhamento), para restaurar ao desligá-lo.
    original: Vec<usize>,
}

impl Queue {
    pub fn current(&self) -> Option<usize> {
        self.pos.and_then(|p| self.items.get(p).copied())
    }

    /// Substitui a fila e começa em `start` (índice dentro de `items`).
    pub fn set(&mut self, items: Vec<usize>, start: usize) {
        self.original = items.clone();
        self.items = items;
        self.pos = if self.items.is_empty() { None } else { Some(start.min(self.items.len() - 1)) };
        if self.shuffle {
            self.shuffle_rest(true);
        }
    }

    /// Restaura uma fila salva sem reembaralhar.
    pub fn restore(&mut self, items: Vec<usize>, pos: Option<usize>) {
        self.original = items.clone();
        self.pos = pos.filter(|&p| p < items.len());
        self.items = items;
    }

    fn shuffle_rest(&mut self, current_first: bool) {
        let mut rng = rand::rng();
        match self.pos {
            Some(p) if current_first => {
                let current = self.items.remove(p);
                self.items.shuffle(&mut rng);
                self.items.insert(0, current);
                self.pos = Some(0);
            }
            _ => self.items.shuffle(&mut rng),
        }
    }

    pub fn set_shuffle(&mut self, on: bool) {
        if on == self.shuffle {
            return;
        }
        self.shuffle = on;
        if on {
            self.original = self.items.clone();
            self.shuffle_rest(true);
        } else {
            let current = self.current();
            // Mantém itens adicionados depois do embaralhamento.
            let mut restored: Vec<usize> = self.original.iter().copied().filter(|i| self.items.contains(i)).collect();
            for i in &self.items {
                if !restored.contains(i) {
                    restored.push(*i);
                }
            }
            self.items = restored;
            self.pos = current.and_then(|c| self.items.iter().position(|&i| i == c));
        }
    }

    /// Avança. `user` indica comando explícito (ignora repetir-uma).
    pub fn next(&mut self, user: bool) -> Option<usize> {
        let len = self.items.len();
        if len == 0 {
            return None;
        }
        if !user && self.repeat == Repeat::One {
            return self.current();
        }
        let next = self.pos.map_or(0, |p| p + 1);
        if next < len {
            self.pos = Some(next);
        } else if self.repeat != Repeat::Off || user {
            if self.shuffle && self.repeat == Repeat::All {
                self.pos = None;
                self.shuffle_rest(false);
            }
            if self.repeat == Repeat::Off {
                return None;
            }
            self.pos = Some(0);
        } else {
            return None;
        }
        self.current()
    }

    pub fn prev(&mut self) -> Option<usize> {
        let len = self.items.len();
        if len == 0 {
            return None;
        }
        let p = self.pos.unwrap_or(0);
        self.pos = Some(if p == 0 { if self.repeat == Repeat::All { len - 1 } else { 0 } } else { p - 1 });
        self.current()
    }

    pub fn jump(&mut self, index: usize) -> Option<usize> {
        if index < self.items.len() {
            self.pos = Some(index);
        }
        self.current()
    }

    pub fn play_next(&mut self, track: usize) {
        let at = self.pos.map_or(0, |p| p + 1).min(self.items.len());
        self.items.insert(at, track);
        self.original.push(track);
    }

    pub fn append(&mut self, tracks: impl IntoIterator<Item = usize>) {
        for t in tracks {
            self.items.push(t);
            self.original.push(t);
        }
    }

    pub fn remove(&mut self, index: usize) {
        if index >= self.items.len() {
            return;
        }
        let removed = self.items.remove(index);
        if let Some(pos) = self.original.iter().position(|&i| i == removed) {
            self.original.remove(pos);
        }
        self.pos = match self.pos {
            Some(p) if index < p => Some(p - 1),
            Some(p) if index == p => {
                if self.items.is_empty() {
                    None
                } else {
                    Some(p.min(self.items.len() - 1))
                }
            }
            other => other,
        };
    }

    pub fn move_item(&mut self, from: usize, to: usize) {
        if from >= self.items.len() || to >= self.items.len() || from == to {
            return;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        self.pos = self.pos.map(|p| {
            if p == from {
                to
            } else if from < p && to >= p {
                p - 1
            } else if from > p && to <= p {
                p + 1
            } else {
                p
            }
        });
    }

    /// Remove tudo exceto a faixa atual.
    pub fn clear_upcoming(&mut self) {
        match self.current() {
            Some(c) => {
                self.items = vec![c];
                self.original = vec![c];
                self.pos = Some(0);
            }
            None => {
                self.items.clear();
                self.original.clear();
            }
        }
    }

    /// Remapeia índices após a biblioteca ser reconstruída.
    pub fn remap(&mut self, map: impl Fn(usize) -> Option<usize>) {
        let current = self.current().and_then(&map);
        self.items = self.items.iter().filter_map(|&i| map(i)).collect();
        self.original = self.original.iter().filter_map(|&i| map(i)).collect();
        self.pos = current.and_then(|c| self.items.iter().position(|&i| i == c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_advance_and_end() {
        let mut q = Queue::default();
        q.set(vec![10, 11, 12], 0);
        assert_eq!(q.next(false), Some(11));
        assert_eq!(q.next(false), Some(12));
        assert_eq!(q.next(false), None);
    }

    #[test]
    fn repeat_all_wraps_and_repeat_one_sticks() {
        let mut q = Queue::default();
        q.repeat = Repeat::All;
        q.set(vec![1, 2], 1);
        assert_eq!(q.next(false), Some(1));
        q.repeat = Repeat::One;
        assert_eq!(q.next(false), Some(1));
        assert_eq!(q.next(true), Some(2));
    }

    #[test]
    fn shuffle_keeps_current_and_restores_order() {
        let mut q = Queue::default();
        q.set((0..50).collect(), 7);
        q.set_shuffle(true);
        assert_eq!(q.current(), Some(7));
        assert_eq!(q.pos, Some(0));
        let mut sorted = q.items.clone();
        sorted.sort();
        assert_eq!(sorted, (0..50).collect::<Vec<_>>());
        q.set_shuffle(false);
        assert_eq!(q.items, (0..50).collect::<Vec<_>>());
        assert_eq!(q.current(), Some(7));
    }

    #[test]
    fn remove_and_move_keep_current() {
        let mut q = Queue::default();
        q.set(vec![1, 2, 3, 4], 2);
        q.remove(0);
        assert_eq!(q.current(), Some(3));
        q.move_item(2, 0);
        assert_eq!(q.items, vec![4, 2, 3]);
        assert_eq!(q.current(), Some(3));
        q.play_next(9);
        assert_eq!(q.items, vec![4, 2, 3, 9]);
    }
}
