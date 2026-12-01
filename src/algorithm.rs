use std::collections::HashMap;
use std::hash::Hash;

pub struct UnionFind<T> {
    parent: HashMap<T, T>,
}

impl<T: Hash + Eq + Clone> UnionFind<T> {
    pub fn new() -> Self {
        Self {
            parent: HashMap::new(),
        }
    }

    pub fn find(&mut self, e: &T) -> T {
        match self.parent.get(e).cloned() {
            None => e.clone(),
            Some(p) => {
                let head = self.find(&p);
                self.parent.insert(e.clone(), head.clone());
                head
            }
        }
    }

    /// a -> b
    pub fn union(&mut self, a: &T, b: &T) -> T {
        let a = self.find(a);
        let b = self.find(b);
        if a != b {
            self.parent.insert(a, b.clone());
        }
        b
    }

    pub fn eq(&mut self, a: &T, b: &T) -> bool {
        let a = self.find(a);
        let b = self.find(b);
        a == b
    }
}
