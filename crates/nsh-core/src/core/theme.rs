//! Scoped design tokens. A provider owns its parser, so identical class
//! strings from different scopes cannot alias in the resolved-style cache.
use std::sync::Arc;

use super::{Core, Key, NO_KEY, NodeId, Tailwind, TextEngine};
use crate::{
    element::{self, ElKind, ElNode, LocalTokens, Owner, Reactive, Tokens},
    tailwind::Theme,
};

#[derive(PartialEq)]
pub(super) enum Layer {
    Json(Box<str>),
    Rust(Arc<Tokens>, LocalTokens),
}

pub(super) struct Provider {
    layer: Layer,
    tokens: Arc<Tokens>,
    pub(super) classes: Tailwind,
}

impl<M: TextEngine> Core<M> {
    pub(super) fn local_tokens(&self, key: Key) -> Option<Arc<Tokens>> {
        let scope = self.nodes[key as usize].theme_scope;
        self.themes.get(&scope).map(|p| p.tokens.clone())
    }

    pub(super) fn theme_classes(&mut self, key: Key) -> &mut Tailwind {
        let scope = self.nodes[key as usize].theme_scope;
        self.themes
            .get_mut(&scope)
            .map_or(&mut self.tailwind, |p| &mut p.classes)
    }

    pub(super) fn host_classes(&mut self, host: NodeId) -> &mut Tailwind {
        match self.key(host) {
            Ok(key) => self.theme_classes(key),
            Err(_) => &mut self.tailwind,
        }
    }

    pub(super) fn node_theme(&self, key: Key) -> &Theme {
        let scope = self.nodes[key as usize].theme_scope;
        self.themes
            .get(&scope)
            .map_or(&self.tailwind, |p| &p.classes)
            .theme()
    }

    fn parent_scope(&self, key: Key) -> Key {
        let parent = self.nodes[key as usize].parent;
        if parent == NO_KEY {
            NO_KEY
        } else {
            self.nodes[parent as usize].theme_scope
        }
    }

    // Bind the layer in the enclosing context. Only the view and its children
    // should see the result, even when they belong to the same Rust component.
    pub(super) fn bind_provider(&self, el: &mut ElNode) -> Option<Owner> {
        let ElKind::ThemeProvider(theme) = &el.kind else {
            return None;
        };
        let theme = theme.clone();
        el.kind = ElKind::Plain;
        let parent = Owner::current();
        let (owner, ()) = element::create_root(|| {
            let layer = match theme {
                Reactive::Static(tokens) => Reactive::Static(tokens),
                Reactive::Bound(read) => {
                    let overrides = element::computed(move || read());
                    Reactive::Bound(std::rc::Rc::new(move || overrides.get()))
                }
            };
            let inherited = element::tokens();
            let initial = self.theme_tokens().under_host(layer.get().over(&inherited));
            let local = LocalTokens(element::signal(Some(Arc::new(initial))));
            element::provide_context(local);
            el.bind_attr(layer, move |attrs, tokens| {
                attrs.rare_mut().theme = Some((tokens, local));
            });
        });
        owner.dispose_with(parent);
        Some(owner)
    }

    pub(super) fn set_scoped_theme(&mut self, key: Key, layer: Layer) {
        if let Some(provider) = self.themes.get_mut(&key) {
            if provider.layer == layer {
                return;
            }
            provider.layer = layer;
        } else {
            let mut classes = Tailwind::new();
            classes.set_theme(self.tailwind.theme().clone());
            let tokens = self.tokens().clone();
            self.themes.insert(
                key,
                Provider {
                    layer,
                    tokens,
                    classes,
                },
            );
        }
        self.retheme(key);
    }

    pub(super) fn inherit_theme(&mut self, key: Key) {
        let scope = self.nodes[key as usize].theme_scope;
        if scope != self.parent_scope(key) {
            self.retheme(key);
        }
    }

    pub(super) fn refresh_themes(&mut self) {
        let roots: Vec<_> = self
            .themes
            .keys()
            .copied()
            .filter(|&key| self.parent_scope(key) == NO_KEY)
            .collect();
        for root in roots {
            self.retheme(root);
        }
    }

    // Process parents before their children, including nested providers.
    // A subtree may already have classes when JS inserts it into a view.
    fn retheme(&mut self, root: Key) {
        let reader = self.theme_tokens();
        let mut pending = vec![(root, self.parent_scope(root))];
        while let Some((key, mut scope)) = pending.pop() {
            let parent = self.themes.get(&scope).map(|p| p.tokens.clone());
            if let Some(provider) = self.themes.get_mut(&key) {
                let parent = parent.as_ref().unwrap_or(&self.components.tokens);
                let resolved = match &provider.layer {
                    Layer::Json(json) => reader.scoped(parent, json),
                    Layer::Rust(overrides, _) => Ok(reader.under_host(overrides.over(parent))),
                };
                match resolved {
                    Ok(tokens) => {
                        provider.classes.set_tokens(&tokens);
                        provider.tokens = Arc::new(tokens);
                        // Rust builds children before insertion. Keep their
                        // enclosing context until the whole path is attached.
                        if let Layer::Rust(_, local) = provider.layer {
                            let tokens = provider.tokens.clone();
                            let _entered = self.components.runtime.enter();
                            if local.0.is_live() && self.in_tree(key) {
                                local.0.set(Some(tokens));
                            }
                        }
                    }
                    Err(error) => {
                        // A detached provider can still be waiting for a
                        // reference supplied by the tree it will join.
                        if self.in_tree(key) {
                            log::warn!("theme provider: {error}");
                        }
                    }
                }
                scope = key;
            }
            let node = &mut self.nodes[key as usize];
            node.theme_scope = scope;
            let id = node.id;
            let named = node.class_names.is_some();
            let parts = node.parts.as_ref().map(|parts| parts.class_names.clone());
            pending.extend(
                self.nodes[key as usize]
                    .children
                    .iter()
                    .copied()
                    .filter(|&child| self.own_child(key, child))
                    .map(|child| (child, scope)),
            );
            if named {
                self.set_classes(key, None, None);
            }
            if let Some(parts) = parts {
                for (part, name) in parts {
                    self.set_part_class(key, part, &name);
                }
            }
            self.retheme_component(key);
            if let Some((own, class, outer)) = self.components.app_classes.get(&id).cloned() {
                let app = self.app_class_list(id, &class);
                let user = self.merge_user(Some(app), outer);
                let list = self.merge_user(own, user);
                self.set_class_list(key, list);
            }
        }
    }
}
