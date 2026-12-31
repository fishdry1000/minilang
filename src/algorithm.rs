use std::{collections::HashMap, hash::Hash};

#[derive(Debug, Clone)]
pub struct UnionMap<T, H> {
    parent: HashMap<T, T>,
    heads: HashMap<T, H>,
}

impl<T, H> Default for UnionMap<T, H> {
    fn default() -> Self {
        Self {
            parent: HashMap::new(),
            heads: HashMap::new(),
        }
    }
}

impl<T: Hash + Eq + Clone, H> UnionMap<T, H> {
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

    pub fn insert<U: Default, E>(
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

    pub fn get(&mut self, e: &T) -> Option<&H> {
        let e = self.find(e);
        self.heads.get(&e)
    }

    pub fn get_mut(&mut self, e: &T) -> Option<&mut H> {
        let e = self.find(e);
        self.heads.get_mut(&e)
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

pub trait StackedStruct {
    fn new_child(&self) -> Self;
    fn parent_field(&mut self) -> &mut Option<Box<Self>>;

    fn into_child(&mut self)
    where
        Self: Sized,
    {
        let c = self.new_child();
        *self.parent_field() = Some(Box::new(std::mem::replace(self, c)));
    }

    fn into_parent(&mut self) -> Option<Self>
    where
        Self: Sized,
    {
        let parent = *self.parent_field().take()?;
        Some(std::mem::replace(self, parent))
    }
}
