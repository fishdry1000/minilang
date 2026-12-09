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

    pub fn set_head<U: Default, E>(
        &mut self,
        e: &T,
        h: H,
        solve: impl Fn(H, H) -> Result<(H, U), E>,
    ) -> Result<U, E> {
        let e = self.find(e);
        let (h, equations) = match self.heads.remove(&e) {
            Some(old) => solve(old, h)?,
            None => (h, U::default()),
        };
        self.heads.insert(e, h);
        Ok(equations)
    }

    pub fn get_head(&mut self, e: &T) -> Option<&H> {
        let e = self.find(e);
        self.heads.get(&e)
    }

    /// a -> b
    pub fn union<U: Default, E>(
        &mut self,
        a: &T,
        b: &T,
        solve: impl Fn(H, H) -> Result<(H, U), E>,
    ) -> Result<U, E> {
        let a = self.find(a);
        let b = self.find(b);
        if a != b {
            let (h, equations) = match (self.heads.remove(&a), self.heads.remove(&b)) {
                (None, None) => (None, U::default()),
                (None, Some(e)) | (Some(e), None) => (Some(e), U::default()),
                (Some(x), Some(y)) => {
                    let (h, equations) = solve(x, y)?;
                    (Some(h), equations)
                }
            };
            if let Some(h) = h {
                self.heads.insert(b.clone(), h);
            };
            self.parent.insert(a, b.clone());
            Ok(equations)
        } else {
            Ok(U::default())
        }
    }

    pub fn eq(&mut self, a: &T, b: &T) -> bool {
        let a = self.find(a);
        let b = self.find(b);
        a == b
    }
}
