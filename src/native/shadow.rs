//! Gives a variable that hides another one its own name, such as `n@1`, so that code
//! generation can tell variables apart by name alone.

use super::check::children_mut;
use super::syntax::{Expr, Program, Stmt};
use std::collections::{HashMap, HashSet};

pub fn separate_names(program: &mut Program) {
    let functions: HashSet<String> = program
        .functions
        .iter()
        .map(|function| function.name.clone())
        .collect();
    for function in &mut program.functions {
        let mut scope = Scope {
            names: HashMap::new(),
            functions: &functions,
        };
        for parameter in &function.params {
            scope.names.insert(parameter.name.clone(), parameter.name.clone());
        }
        scope.block(&mut function.body, &mut 0);
    }
}

/// The variables visible at some point, and the names they go by from now on.
#[derive(Clone)]
struct Scope<'a> {
    names: HashMap<String, String>,
    functions: &'a HashSet<String>,
}

impl Scope<'_> {
    fn declare(&mut self, name: &mut String, count: &mut usize) {
        let source_name = name.clone();
        if self.names.contains_key(name) {
            *count += 1;
            // `@` can't be part of a name in source code.
            *name = format!("{source_name}@{count}");
        }
        self.names.insert(source_name, name.clone());
    }

    fn rename(&self, name: &mut String) {
        if let Some(current) = self.names.get(name) {
            name.clone_from(current);
        }
    }

    /// Renames a function value that is called, or the receiver in `receiver.function()`,
    /// which the parser writes as `receiver__function`.
    fn call(&self, name: &mut String) {
        if self.functions.contains(name) {
            return;
        }
        match name.split_once("__") {
            Some((receiver, function)) if !self.names.contains_key(name) => {
                let mut receiver = receiver.to_owned();
                self.rename(&mut receiver);
                *name = format!("{receiver}__{function}");
            }
            _ => self.rename(name),
        }
    }

    /// Renames inside a nested block, whose own variables end with it.
    fn nested(&self, body: &mut [Stmt], count: &mut usize) {
        self.clone().block(body, count);
    }

    fn block(&mut self, statements: &mut [Stmt], count: &mut usize) {
        for statement in statements {
            self.statement(statement, count);
        }
    }

    fn statement(&mut self, statement: &mut Stmt, count: &mut usize) {
        match statement {
            Stmt::Stop | Stmt::Skip => {}
            Stmt::Let { name, value, .. } => {
                // The value still sees the variable that is about to be hidden.
                self.expression(value, count);
                self.declare(name, count);
            }
            Stmt::Assign { name, value, .. } => {
                self.rename(name);
                self.expression(value, count);
            }
            Stmt::IndexAssign { base, index, value } => {
                self.expression(base, count);
                self.expression(index, count);
                self.expression(value, count);
            }
            Stmt::FieldAssign { target, value } => {
                self.expression(target, count);
                self.expression(value, count);
            }
            Stmt::Return(value) | Stmt::Expr(value) | Stmt::Panic { value, .. } => {
                self.expression(value, count);
            }
            Stmt::While { condition, body } => {
                self.expression(condition, count);
                self.nested(body, count);
            }
            Stmt::If {
                condition,
                then_body,
                else_body,
            } => {
                self.expression(condition, count);
                self.nested(then_body, count);
                self.nested(else_body, count);
            }
            Stmt::For {
                init,
                condition,
                step,
                body,
            } => {
                let mut inside = self.clone();
                inside.statement(init, count);
                inside.expression(condition, count);
                inside.statement(step, count);
                inside.nested(body, count);
            }
            Stmt::ForIn {
                names,
                iterable,
                body,
            } => {
                self.expression(iterable, count);
                let mut inside = self.clone();
                for name in names {
                    inside.declare(name, count);
                }
                inside.nested(body, count);
            }
            Stmt::TryCatch {
                body,
                binding,
                catch_body,
            } => {
                self.nested(body, count);
                let mut inside = self.clone();
                inside.declare(binding, count);
                inside.nested(catch_body, count);
            }
        }
    }

    fn expression(&self, expression: &mut Expr, count: &mut usize) {
        match expression {
            Expr::Name(name) => self.rename(name),
            // Parameters of closures and what match arms bind are only visible there,
            // and can't be assigned to, so they may keep hiding other names.
            Expr::Closure { params, body, .. } => {
                let mut inside = self.clone();
                for parameter in params {
                    inside.names.insert(parameter.name.clone(), parameter.name.clone());
                }
                inside.expression(body, count);
            }
            Expr::Match { subject, arms } => {
                self.expression(subject, count);
                for arm in arms {
                    let mut inside = self.clone();
                    if let Some(binding) = &arm.binding {
                        inside.names.remove(binding);
                    }
                    inside.expression(&mut arm.body, count);
                }
            }
            Expr::Block(statements) => self.nested(statements, count),
            _ => {
                if let Expr::Call { name, .. } = expression {
                    self.call(name);
                }
                for child in children_mut(expression) {
                    self.expression(child, count);
                }
            }
        }
    }
}
