use std::{collections::HashMap, hash::Hash};

#[derive(Debug)]
pub struct UnionFind<T, H> {
    parent: HashMap<T, T>,
    heads: HashMap<T, H>,
}

impl<T, H> Default for UnionFind<T, H> {
    fn default() -> Self {
        Self {
            parent: HashMap::new(),
            heads: HashMap::new(),
        }
    }
}

impl<T: Hash + Eq + Clone, H> UnionFind<T, H> {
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

    pub fn set_head<S: ConflictSolver<H>>(
        &mut self,
        e: &T,
        h: H,
        solver: &mut S,
    ) -> Result<(), S::Error> {
        let e = self.find(e);
        let h = match self.heads.remove(&e) {
            Some(old) => solver.solve(old, h)?,
            None => h,
        };
        self.heads.insert(e, h);
        Ok(())
    }

    pub fn get_head(&mut self, e: &T) -> Option<&H> {
        let e = self.find(e);
        self.heads.get(&e)
    }

    /// a -> b
    pub fn union<S: ConflictSolver<H>>(
        &mut self,
        a: &T,
        b: &T,
        solver: &mut S,
    ) -> Result<T, S::Error> {
        let a = self.find(a);
        let b = self.find(b);
        if a != b {
            let h = match (self.heads.remove(&a), self.heads.remove(&b)) {
                (None, None) => None,
                (None, Some(e)) | (Some(e), None) => Some(e),
                (Some(x), Some(y)) => Some(solver.solve(x, y)?),
            };
            if let Some(h) = h {
                self.heads.insert(b.clone(), h);
            };
            self.parent.insert(a, b.clone());
        }
        Ok(b)
    }

    pub fn eq(&mut self, a: &T, b: &T) -> bool {
        let a = self.find(a);
        let b = self.find(b);
        a == b
    }
}

pub trait ConflictSolver<T> {
    type Error;
    fn solve(&mut self, a: T, b: T) -> Result<T, Self::Error>;
}
