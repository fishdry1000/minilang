use std::collections::{HashMap, HashSet};

use super::{TypeId, TypeNode, TypeScheme, Unifier};
use crate::error::CompileError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct ApplyConstraint {
    pub(super) callee: TypeId,
    pub(super) argument: TypeId,
    pub(super) result: TypeId,
}

impl ApplyConstraint {
    pub(super) fn types(&self) -> [TypeId; 3] {
        [self.callee, self.argument, self.result]
    }

    pub(super) fn remap(self, mut ty: impl FnMut(TypeId) -> TypeId) -> Self {
        Self {
            callee: ty(self.callee),
            argument: ty(self.argument),
            result: ty(self.result),
        }
    }
}

enum ApplicationStep {
    Arrow {
        from: TypeId,
        to: TypeId,
        applications: Option<Vec<ApplyConstraint>>,
    },
    InferArrow,
    Project(ApplyConstraint),
    Pending,
}

impl Unifier {
    pub(super) fn begin_binding(&mut self) {
        self.application_frames.push(Vec::new());
    }

    pub(super) fn defer_application(&mut self, constraint: ApplyConstraint) {
        self.application_frames.last_mut().unwrap().push(constraint);
    }

    pub(super) fn solve_current_applications(&mut self) -> Result<(), CompileError> {
        let pending = std::mem::take(self.application_frames.last_mut().unwrap());
        let pending = self.solve_applications(pending)?;
        *self.application_frames.last_mut().unwrap() = pending;
        Ok(())
    }

    pub(super) fn finish_transform(
        &mut self,
        function: TypeId,
        from: TypeId,
        to: TypeId,
    ) -> Result<(), CompileError> {
        let pending = self.application_frames.pop().unwrap();
        let applications = self.solve_applications(pending)?;
        self.set_head(
            function,
            TypeNode::Arrow {
                from,
                to,
                applications: Some(applications),
            },
        )
    }

    pub(super) fn finish_binding(
        &mut self,
        bindings: &[TypeId],
        outer: Vec<TypeId>,
    ) -> Result<Vec<TypeScheme>, CompileError> {
        let pending = self.application_frames.pop().unwrap();
        self.application_frames.last_mut().unwrap().extend(pending);
        self.solve_current_applications()?;

        // The initializer runs once. Outstanding applications have to agree across all uses.
        let eager_types: Vec<_> = self
            .application_frames
            .iter()
            .flatten()
            .flat_map(ApplyConstraint::types)
            .collect();
        let environment = self.reachable_types(outer.into_iter().chain(eager_types));
        Ok(bindings
            .iter()
            .map(|&binding| self.generalize(binding, &environment))
            .collect())
    }

    pub(super) fn finish_program(&mut self) -> Result<(), CompileError> {
        let pending = self.application_frames.pop().unwrap();
        if let Some(application) = self.solve_applications(pending)?.first() {
            return Err(CompileError::AmbiguousApplication(
                self.tree(application.callee, &mut HashSet::new()),
                self.tree(application.argument, &mut HashSet::new()),
            ));
        }
        Ok(())
    }

    fn reachable_types(&mut self, roots: impl IntoIterator<Item = TypeId>) -> HashSet<TypeId> {
        let mut pending: Vec<_> = roots.into_iter().collect();
        let mut reached = HashSet::new();
        while let Some(ty) = pending.pop() {
            let ty = self.head.find(&ty);
            if reached.insert(ty)
                && let Some(node) = self.head.get(&ty)
            {
                pending.extend(node.children());
            }
        }
        reached
    }

    fn solve_applications(
        &mut self,
        mut pending: Vec<ApplyConstraint>,
    ) -> Result<Vec<ApplyConstraint>, CompileError> {
        // Track recursive obligations once, but revisit solved arrows when unification
        // adds requirements from a concrete closure.
        let mut checked = HashSet::new();
        let mut known: HashSet<_> = pending.iter().copied().collect();
        loop {
            let revision = self.revision;
            let mut unresolved = Vec::new();
            while let Some(mut application) = pending.pop() {
                let mut projections = HashSet::new();
                loop {
                    application = application.remap(|ty| self.head.find(&ty));
                    match self.application_step(application)? {
                        ApplicationStep::Arrow {
                            from,
                            to,
                            applications,
                        } => {
                            self.equate(application.argument, from)?;
                            self.equate(application.result, to)?;
                            if let Some(applications) = applications {
                                for required in applications {
                                    if known.insert(required) {
                                        pending.push(required);
                                    }
                                }
                                checked.insert(application);
                            } else {
                                unresolved.push(application);
                            }
                            break;
                        }
                        ApplicationStep::InferArrow => {
                            self.set_head(
                                application.callee,
                                TypeNode::Arrow {
                                    from: application.argument,
                                    to: application.result,
                                    applications: None,
                                },
                            )?;
                            // The inferred arrow can acquire body constraints from another equation.
                            unresolved.push(application);
                            break;
                        }
                        ApplicationStep::Project(next) => {
                            if !projections.insert((application.callee, application.argument)) {
                                return Err(CompileError::RecursiveApplication);
                            }
                            application = next;
                        }
                        ApplicationStep::Pending => {
                            unresolved.push(application);
                            break;
                        }
                    }
                }
            }
            let mut distinct = Vec::new();
            let mut results = HashMap::new();
            for application in unresolved {
                let application = application.remap(|ty| self.head.find(&ty));
                let inputs = (application.callee, application.argument);
                if let Some(&result) = results.get(&inputs) {
                    self.equate(application.result, result)?;
                } else {
                    results.insert(inputs, application.result);
                    distinct.push(application);
                }
            }
            if self.revision == revision {
                return Ok(distinct);
            }
            pending.extend(distinct);
            pending.extend(checked.iter().copied());
        }
    }

    fn application_step(
        &mut self,
        application: ApplyConstraint,
    ) -> Result<ApplicationStep, CompileError> {
        let callee = self.head.get(&application.callee).cloned();
        let argument = self.head.get(&application.argument).cloned();
        // These argument shapes cannot be used for tuple/union dispatch.
        let arrow_only = matches!(
            &argument,
            Some(TypeNode::Scalar(_) | TypeNode::Arrow { .. })
        ) || matches!(&argument, Some(TypeNode::Tuple(fields)) if fields.is_empty());

        let (fields, payload, index, len, tuple_is_callee) = match (callee, argument) {
            (
                Some(TypeNode::Arrow {
                    from,
                    to,
                    applications,
                }),
                _,
            ) => {
                return Ok(ApplicationStep::Arrow {
                    from,
                    to,
                    applications,
                });
            }
            (None, _) if arrow_only => return Ok(ApplicationStep::InferArrow),
            (None, _) => return Ok(ApplicationStep::Pending),
            (Some(TypeNode::Tuple(fields)), None) if !fields.is_empty() => {
                return Ok(ApplicationStep::Pending);
            }
            (Some(TypeNode::Union { len, .. }), None) if len > 0 => {
                return Ok(ApplicationStep::Pending);
            }
            (
                Some(TypeNode::Tuple(fields)),
                Some(TypeNode::Union {
                    payload,
                    index,
                    len,
                }),
            ) => (fields, payload, index, len, true),
            (
                Some(TypeNode::Union {
                    payload,
                    index,
                    len,
                }),
                Some(TypeNode::Tuple(fields)),
            ) => (fields, payload, index, len, false),
            _ => {
                return Err(CompileError::InvalidApplication(
                    self.tree(application.callee, &mut HashSet::new()),
                    self.tree(application.argument, &mut HashSet::new()),
                ));
            }
        };
        if fields.len() != len {
            return Err(CompileError::ApplicationLength {
                tuple: fields.len(),
                union: len,
            });
        }
        let Some(&field) = fields.get(index) else {
            return Err(CompileError::InvalidUnionIndex { index, len });
        };
        let (callee, argument) = if tuple_is_callee {
            (field, payload)
        } else {
            (payload, field)
        };
        Ok(ApplicationStep::Project(ApplyConstraint {
            callee,
            argument,
            ..application
        }))
    }
}
