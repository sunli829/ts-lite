//! Statements.

use tsl_hir as hir;

use super::{Finally, FnBuilder};
use crate::*;

impl<'a> FnBuilder<'a> {
    pub(super) fn stmts(&mut self, stmts: &[hir::Stmt]) {
        for s in stmts {
            self.stmt(s);
        }
    }

    /// The variable box held by the box in capture `index` (see
    /// [`Place::CaptureCell`]).
    pub(super) fn cell_box(&mut self, index: u32) -> Var {
        let cell = self.new_var(MTy::Ref);
        self.emit(Inst::CaptureGet {
            dst: cell,
            env: Var(0),
            index,
        });
        let boxed = self.new_var(MTy::Ref);
        self.emit(Inst::BoxGet {
            dst: boxed,
            boxed: cell,
        });
        boxed
    }

    fn stmt(&mut self, s: &hir::Stmt) {
        match s {
            hir::Stmt::Let { local, init } => {
                let dst = self.locals[local.0 as usize];
                if let Some(v) = self.expr(init) {
                    if self.boxed[local.0 as usize] {
                        // A fresh box per execution of the declaration (each
                        // loop iteration gets its own variable).
                        let is_ref = self.vars[v.0 as usize].is_ref();
                        self.emit(Inst::BoxNew { dst, is_ref });
                        self.emit(Inst::BoxSet {
                            boxed: dst,
                            value: v,
                        });
                    } else {
                        self.copy_to_local(dst, v);
                    }
                }
            }
            hir::Stmt::InitGlobal { global, init } => {
                if let Some(v) = self.expr(init) {
                    self.emit(Inst::GlobalSet {
                        global: global.0,
                        src: v,
                    });
                }
            }
            hir::Stmt::Expr(e) => {
                self.expr(e);
            }
            hir::Stmt::Return(value) => {
                let mut v = value.as_ref().and_then(|e| self.expr(e));
                if !self.finallies.is_empty() {
                    if let Some(x) = v {
                        // The value is computed before `finally` runs.
                        let copy = self.new_var(self.vars[x.0 as usize]);
                        self.emit(Inst::Copy { dst: copy, src: x });
                        v = Some(copy);
                    }
                    self.run_finallies(0);
                }
                self.terminate(Terminator::Return(v));
                self.after_jump();
            }
            hir::Stmt::Throw(e) => {
                let v = self.expr(e).expect("error value");
                self.with_span(e.span, |this| this.terminate(Terminator::Throw(v)));
                self.after_jump();
            }
            hir::Stmt::Try {
                body,
                catch,
                finally,
            } => self.try_stmt(body, catch.as_ref(), finally.as_ref()),
            hir::Stmt::If { cond, then, else_ } => {
                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let join = self.new_block();
                self.branch_on(cond, then_bb, else_bb);
                self.switch_to(then_bb);
                self.stmts(then);
                self.jump(join);
                self.switch_to(else_bb);
                self.stmts(else_);
                self.jump(join);
                self.switch_to(join);
            }
            hir::Stmt::Loop {
                label,
                pre_cond,
                body,
                update,
                post_cond,
            } => {
                let head = self.new_block();
                let body_bb = self.new_block();
                let cont = self.new_block();
                let exit = self.new_block();
                self.jumps
                    .insert(*label, (exit, Some(cont), self.finallies.len()));
                self.jump(head);
                self.switch_to(head);
                match pre_cond {
                    Some(c) => self.branch_on(c, body_bb, exit),
                    None => self.jump(body_bb),
                }
                self.switch_to(body_bb);
                self.stmts(body);
                self.jump(cont);
                self.switch_to(cont);
                if let Some(u) = update {
                    self.expr(u);
                }
                match post_cond {
                    Some(c) => self.branch_on(c, head, exit),
                    None => self.jump(head),
                }
                self.switch_to(exit);
            }
            hir::Stmt::Labeled { label, body } => {
                let exit = self.new_block();
                self.jumps
                    .insert(*label, (exit, None, self.finallies.len()));
                self.stmts(body);
                self.jump(exit);
                self.switch_to(exit);
            }
            // (Execution continues after the `switch`.)
            hir::Stmt::Exhausted => {}
            hir::Stmt::Break(label) => {
                let (target, _, depth) = self.jumps[label];
                self.run_finallies(depth);
                self.jump(target);
                self.after_jump();
            }
            hir::Stmt::Continue(label) => {
                let (_, target, depth) = self.jumps[label];
                self.run_finallies(depth);
                self.jump(target.expect("continue target is a loop"));
                self.after_jump();
            }
            hir::Stmt::Block(b) => self.stmts(b),
        }
    }

    /// Emits the code of the active `finally` blocks above `depth`
    /// (innermost first), each outside its own `try`.
    fn run_finallies(&mut self, depth: usize) {
        for i in (depth..self.finallies.len()).rev() {
            let fin = self.finallies[i].clone();
            let saved_handlers = self.handlers.clone();
            let saved_finallies = self.finallies.split_off(i);
            self.handlers.truncate(fin.handler_depth);
            let bb = self.new_block();
            self.jump(bb);
            self.switch_to(bb);
            self.stmts(&fin.stmts);
            self.finallies.extend(saved_finallies);
            self.handlers = saved_handlers;
            // Continue in a block that has the original handler again.
            let next = self.new_block();
            self.jump(next);
            self.switch_to(next);
        }
    }

    /// Stores the caught error in the catch variable.
    fn bind_catch(&mut self, local: Option<hir::LocalId>, exc: Var) {
        let Some(l) = local else {
            return;
        };
        let dst = self.locals[l.0 as usize];
        if self.boxed[l.0 as usize] {
            self.emit(Inst::BoxNew { dst, is_ref: true });
            self.emit(Inst::BoxSet {
                boxed: dst,
                value: exc,
            });
        } else {
            self.emit(Inst::Copy { dst, src: exc });
        }
    }

    fn try_stmt(
        &mut self,
        body: &[hir::Stmt],
        catch: Option<&(Option<hir::LocalId>, Vec<hir::Stmt>)>,
        finally: Option<&Vec<hir::Stmt>>,
    ) {
        let after = self.new_block();
        // An outer region that catches everything for `finally`.
        let fin = finally.map(|stmts| {
            let handler = self.new_block();
            let exc = self.new_var(MTy::Ref);
            let depth = self.handlers.len();
            self.handlers.push((handler, exc));
            self.finallies.push(Finally {
                stmts: stmts.clone(),
                handler_depth: depth,
            });
            (handler, exc)
        });
        let join = self.new_block();
        match catch {
            Some((local, catch_body)) => {
                // Created before the catch handler is pushed: the catch body
                // is protected only by the outer handlers.
                let catch_bb = self.new_block();
                let exc = self.new_var(MTy::Ref);
                self.handlers.push((catch_bb, exc));
                let body_bb = self.new_block();
                self.jump(body_bb);
                self.switch_to(body_bb);
                self.stmts(body);
                self.jump(join);
                self.handlers.pop();
                self.switch_to(catch_bb);
                self.bind_catch(*local, exc);
                self.stmts(catch_body);
                self.jump(join);
            }
            None => {
                let body_bb = self.new_block();
                self.jump(body_bb);
                self.switch_to(body_bb);
                self.stmts(body);
                self.jump(join);
            }
        }
        match (fin, finally) {
            (Some((handler, exc)), Some(stmts)) => {
                self.handlers.pop();
                self.finallies.pop();
                // Normal completion.
                let normal = self.new_block();
                self.switch_to(join);
                self.jump(normal);
                self.switch_to(normal);
                self.stmts(stmts);
                self.jump(after);
                // Exceptional completion: run `finally`, then rethrow.
                let fin_bb = self.new_block();
                self.switch_to(handler);
                self.jump(fin_bb);
                self.switch_to(fin_bb);
                self.stmts(stmts);
                self.terminate(Terminator::Throw(exc));
            }
            _ => {
                self.switch_to(join);
                self.jump(after);
            }
        }
        self.switch_to(after);
    }
}
