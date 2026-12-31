//! One graph per solver invocation. Type vertices are union-find representatives;
//! application vertices retain their own identity even when results unify.
use super::{Call, Operation, TypeId};
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CallId(usize);

#[derive(Debug, Default)]
struct Edges {
    producers: Vec<CallId>,
    consumers: Vec<CallId>,
    waiting: Vec<CallId>,
}

#[derive(Debug, PartialEq, Eq)]
enum State {
    Queued,
    Deferred,
    Solved,
    Shared,
}

#[derive(Debug)]
struct Application {
    call: Call,
    state: State,
}

type Key = (TypeId, TypeId, Operation);

impl Application {
    fn key(&self) -> Key {
        (self.call.callee, self.call.argument, self.call.op)
    }
}

#[derive(Debug, Default)]
pub(super) struct CallGraph {
    nodes: Vec<Application>,
    edges: HashMap<TypeId, Edges>,
    queue: VecDeque<CallId>,
    shared: HashMap<Key, CallId>,
}

impl CallGraph {
    pub(super) fn add(&mut self, call: Call) {
        let id = CallId(self.nodes.len());
        self.nodes.push(Application {
            call,
            state: State::Queued,
        });
        self.queue.push_back(id);
        self.edges
            .entry(call.result)
            .or_default()
            .producers
            .push(id);
        self.depend(id, call.callee);
        if call.argument != call.callee {
            self.depend(id, call.argument);
        }
    }

    fn depend(&mut self, id: CallId, ty: TypeId) {
        self.edges.entry(ty).or_default().consumers.push(id);
    }

    pub(super) fn pop(&mut self) -> Option<(CallId, Call)> {
        let id = self.queue.pop_front()?;
        let node = &mut self.nodes[id.0];
        // Mark before unification: the node must not wake itself.
        node.state = State::Solved;
        Some((id, node.call))
    }

    pub(super) fn defer(&mut self, id: CallId, blocker: TypeId) {
        self.edges.entry(blocker).or_default().waiting.push(id);
        self.nodes[id.0].state = State::Deferred;
    }

    pub(super) fn share(&mut self, id: CallId) -> Option<TypeId> {
        let key = self.nodes[id.0].key();
        if let Some(prev) = self.shared.get(&key) {
            return Some(self.nodes[prev.0].call.result);
        }
        self.nodes[id.0].state = State::Shared;
        self.shared.insert(key, id);
        None
    }

    pub(super) fn wake(&mut self, ty: TypeId) {
        if let Some(edges) = self.edges.get_mut(&ty) {
            for id in edges.waiting.drain(..) {
                let node = &mut self.nodes[id.0];
                if node.state == State::Deferred {
                    node.state = State::Queued;
                    self.queue.push_back(id);
                }
            }
        }
    }

    // Re-key only affected calls. Congruence goes from inputs to outputs;
    // merging producers never equates their arguments or callees.
    pub(super) fn merge(&mut self, from: TypeId, to: TypeId) -> Vec<(TypeId, TypeId)> {
        let mut equalities = Vec::new();
        let Some(edges) = self.edges.remove(&from) else {
            return equalities;
        };
        for id in &edges.producers {
            self.nodes[id.0].call.result = to;
        }
        for &id in &edges.consumers {
            let node = &mut self.nodes[id.0];
            if node.call.callee != from && node.call.argument != from {
                continue;
            }
            if node.state == State::Shared {
                self.shared.remove(&node.key());
            }
            if node.call.callee == from {
                node.call.callee = to;
            }
            if node.call.argument == from {
                node.call.argument = to;
            }
            if node.state == State::Shared {
                node.state = State::Solved;
                let result = node.call.result;
                if let Some(other) = self.share(id) {
                    equalities.push((result, other));
                }
            }
        }
        let target = self.edges.entry(to).or_default();
        target.waiting.extend(edges.waiting);
        target.producers.extend(edges.producers);
        target.consumers.extend(edges.consumers);
        equalities
    }

    pub(super) fn residual(self) -> impl Iterator<Item = Call> {
        self.nodes
            .into_iter()
            .filter_map(|n| (n.state == State::Deferred).then_some(n.call))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TypeId::Var;

    fn call(callee: usize, argument: usize, result: usize) -> Call {
        Call {
            op: Operation::Apply(1),
            callee: Var(callee),
            argument: Var(argument),
            result: Var(result),
        }
    }

    #[test]
    fn merging_results_keeps_both_obligations_and_distinct_inputs() {
        let mut graph = CallGraph::default();
        graph.add(call(1, 2, 3));
        graph.add(call(4, 5, 6));
        assert!(graph.merge(Var(3), Var(6)).is_empty());
        for expected in [call(1, 2, 6), call(4, 5, 6)] {
            let (id, edge) = graph.pop().unwrap();
            assert_eq!(edge, expected);
            graph.defer(id, edge.callee);
        }
        assert_eq!(graph.residual().count(), 2);
    }

    #[test]
    fn reindexing_only_merges_results_when_both_inputs_match() {
        let mut graph = CallGraph::default();
        graph.add(call(1, 2, 3));
        graph.add(call(4, 5, 6));
        while let Some((id, _)) = graph.pop() {
            assert_eq!(graph.share(id), None);
        }
        assert!(graph.merge(Var(1), Var(4)).is_empty());
        assert_eq!(graph.merge(Var(2), Var(5)), vec![(Var(3), Var(6))]);
        graph.merge(Var(6), Var(7));
        graph.add(call(4, 5, 8));
        let (id, _) = graph.pop().unwrap();
        assert_eq!(graph.share(id), Some(Var(7)));
    }

    #[test]
    fn only_dependent_calls_wake_and_only_once() {
        let mut graph = CallGraph::default();
        graph.add(call(1, 2, 3));
        graph.add(call(4, 5, 6));
        while let Some((id, edge)) = graph.pop() {
            graph.defer(id, edge.callee);
            graph.defer(id, edge.argument);
        }
        graph.merge(Var(1), Var(7));
        graph.wake(Var(7));
        graph.wake(Var(2));
        assert_eq!(graph.pop().unwrap().1, call(7, 2, 3));
        assert!(graph.pop().is_none());
        assert_eq!(graph.residual().collect::<Vec<_>>(), [call(4, 5, 6)]);
    }
}
