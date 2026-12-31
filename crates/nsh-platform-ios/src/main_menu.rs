//! The application menu (`Menu.setApplicationMenu`) as UIKit's main menu:
//! iPadOS 26 and later show it as the menu bar, earlier ones list its
//! shortcuts while Command is held on a hardware keyboard.
//!
//! UIKit asks the app delegate, which NSH's standalone apps own, to build
//! the menu ([`build`], `buildMenuWithBuilder:`) and to run a chosen command
//! ([`choose`]). An app embedding NSH has a delegate and a menu of its own,
//! where nothing is added.
//!
//! What UIKit gives, and what follows from it:
//!
//! - A key goes to the first responder's `pressesBegan:` first; the menu's
//!   command runs only when the press reaches UIKit. A key `nsh/keymap`
//!   ([`crate::keymap`]) or a capture rule consumes never chooses an item, so
//!   one press runs one of them.
//! - A text field takes its own editing keys and typed characters before the
//!   menu. An input method does not: while it composes, no item is chosen
//!   ([`can_choose`]).
//! - Of two commands with one shortcut UIKit runs the first, and raises when
//!   they are inserted together: the app's first item keeps the shortcut, and
//!   the system's commands that use one of the app's go.
//! - The system's menu has the edit roles and Close already, and an iPad app
//!   does not quit, hide or minimize: items with a role are left out, but
//!   About with a handler of its own.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    ptr::NonNull,
    sync::{Arc, Weak},
};

use block2::RcBlock;
use nsh_core::{
    desktop::{Key, MenuAction, MenuItem, MenuRole, Shortcut},
    keymap::shifted,
};
use objc2::{
    MainThreadMarker, MainThreadOnly, Message, ProtocolType,
    rc::Retained,
    runtime::{AnyObject, NSObjectProtocol, ProtocolObject},
    sel,
};
use objc2_foundation::{NSArray, NSNumber, NSString};
use objc2_ui_kit::{
    UIApplication, UICommand, UIKeyCommand, UIKeyInputDelete, UIKeyInputDownArrow, UIKeyInputEnd,
    UIKeyInputEscape, UIKeyInputHome, UIKeyInputLeftArrow, UIKeyInputPageDown, UIKeyInputPageUp,
    UIKeyInputRightArrow, UIKeyInputUpArrow, UIKeyModifierFlags, UIMenu, UIMenuApplication,
    UIMenuBuilder, UIMenuEdit, UIMenuElement, UIMenuElementAttributes, UIMenuElementState,
    UIMenuFile, UIMenuFormat, UIMenuHelp, UIMenuIdentifier, UIMenuOptions, UIMenuSystem,
    UIMenuView, UIMenuWindow, UITextInput, UIView, UIWindowScene,
};

use crate::{
    mount::{MounterCell, SharedMounter},
    navigation::{first_responder, menu_select, system_image},
};

/// The menu an app set, and the items UIKit has commands for.
struct Installed {
    owner: Weak<MounterCell>,
    items: Arc<[MenuItem]>,
    /// The items of the last build; a command's property list is its
    /// item's place here after `first`.
    built: Vec<MenuAction>,
    /// The number of the first of [`Self::built`].
    first: isize,
}

thread_local! {
    /// The number of the next command. It grows with every build, so a
    /// command of an older menu chooses nothing.
    static NEXT: Cell<isize> = const { Cell::new(0) };
    static MENU: RefCell<Option<Installed>> = const { RefCell::new(None) };
}

/// `DesktopCommand::SetMenu` of the app `mounter` shows: replaces the menu;
/// `None` restores the system's, unless another app has set its own since.
pub(crate) fn set(mounter: &SharedMounter, items: Option<Arc<[MenuItem]>>, mtm: MainThreadMarker) {
    let owner = Arc::downgrade(mounter);
    // An app stopping as the process exits may find the menu gone.
    let changed = MENU.try_with(|menu| {
        let mut menu = menu.borrow_mut();
        let own = menu.as_ref().is_some_and(|m| m.owner.ptr_eq(&owner));
        match items {
            Some(items) => {
                if own && menu.as_ref().is_some_and(|m| m.items == items) {
                    return false;
                }
                *menu = Some(Installed {
                    owner,
                    items,
                    built: Vec::new(),
                    first: 0,
                });
                true
            }
            None => own && menu.take().is_some(),
        }
    });
    if changed == Ok(true) {
        UIMenuSystem::mainSystem(mtm).setNeedsRebuild();
    }
}

impl Installed {
    fn item(&self, command: &AnyObject) -> Option<&MenuAction> {
        let number = command
            .downcast_ref::<UICommand>()?
            .propertyList()?
            .downcast::<NSNumber>()
            .ok()?
            .as_isize();
        self.built.get(usize::try_from(number - self.first).ok()?)
    }
}

/// The app's item for `command`, with the surface it belongs to.
fn item(command: &AnyObject) -> Option<(SharedMounter, MenuAction)> {
    MENU.with_borrow(|menu| {
        let menu = menu.as_ref()?;
        Some((menu.owner.upgrade()?, menu.item(command)?.clone()))
    })
}

/// `nshApplicationMenu:`: reports the chosen item to the app.
pub(crate) fn choose(command: &UICommand) {
    if let Some((mounter, action)) = item(command) {
        menu_select(&mounter, command.mtm(), action.id, None);
    }
}

/// Whether the item of `sender` can be chosen now: not while an input
/// method composes, nor while text is edited when its `when` says so. UIKit
/// asks the same for a key and for the menu bar, which grays the item out.
pub(crate) fn can_choose(sender: Option<&AnyObject>, mtm: MainThreadMarker) -> bool {
    let Some((_, action)) = sender.and_then(item) else {
        return false;
    };
    let Some(focused) = focused(mtm) else {
        return action.enabled;
    };
    // Asked of the view: the inputs inherit the protocol.
    let text = <dyn UITextInput>::protocol().is_some_and(|p| focused.conformsToProtocol(p));
    action.enabled
        && !(text
            && (crate::input::marked_text(&focused).is_some() || !action.fires_while_editing()))
}

/// The view with the keyboard focus in the app's key window.
fn focused(mtm: MainThreadMarker) -> Option<Retained<UIView>> {
    let window = UIApplication::sharedApplication(mtm)
        .connectedScenes()
        .iter()
        .filter_map(|scene| scene.downcast::<UIWindowScene>().ok())
        .find_map(|scene| scene.keyWindow())?;
    first_responder(&window)
}

/// `buildMenuWithBuilder:` of the app delegate: adds the app's menu to the
/// system's main menu. A menu titled as one of the system's (File, View) adds
/// to it, whatever language each is in, as does one that has a role's items:
/// Edit's, or About.
pub(crate) fn build(builder: &ProtocolObject<dyn UIMenuBuilder>) {
    let mtm = builder.mtm();
    if !builder
        .system()
        .isEqual(Some(&UIMenuSystem::mainSystem(mtm)))
    {
        return;
    }
    let Some(items) = MENU.with_borrow(|menu| Some(menu.as_ref()?.items.clone())) else {
        return;
    };
    let first = NEXT.get();
    let mut commands = Commands {
        mtm,
        first,
        built: Vec::new(),
        shortcuts: HashSet::new(),
    };
    let menus: Vec<_> = items
        .iter()
        .filter_map(|item| {
            let (label, nested, enabled) = match item {
                MenuItem::Submenu {
                    label,
                    items,
                    enabled,
                    ..
                } => (label.as_str(), items.as_slice(), *enabled),
                // Beside the menus: the app menu's.
                MenuItem::Action(_) => ("", std::slice::from_ref(item), true),
                MenuItem::Separator => return None,
            };
            let elements = commands.elements(nested, enabled);
            (!elements.is_empty()).then_some((label, nested, elements))
        })
        .collect();
    // SAFETY: UIKit's constants.
    let system = unsafe {
        [
            UIMenuApplication,
            UIMenuFile,
            UIMenuEdit,
            UIMenuFormat,
            UIMenuView,
            UIMenuWindow,
            UIMenuHelp,
        ]
    };
    let [application, _, edit, _, _, window, _] = system;
    for id in system {
        if let Some(menu) = builder.menuForIdentifier(id) {
            commands.free_shortcuts(builder, &menu);
        }
    }
    for (label, nested, elements) in menus {
        let titled = system
            .into_iter()
            .find(|id| {
                builder
                    .menuForIdentifier(id)
                    .is_some_and(|menu| menu.title().to_string() == label)
            })
            .or_else(|| {
                let id = standard_menu(label)?;
                let menu = builder.menuForIdentifier(id)?;
                retitle(builder, &menu, label);
                Some(id)
            });
        let into = titled.or_else(|| {
            if label.is_empty() || has_role(nested, |role| role == MenuRole::About) {
                Some(application)
            } else {
                has_role(nested, MenuRole::edits_text).then_some(edit)
            }
        });
        match into {
            Some(id) => {
                let section = submenu("", None, UIMenuOptions::DisplayInline, &elements, mtm);
                if id == application || id == edit {
                    builder.insertChildMenu_atEndOfMenuForIdentifier(&section, id);
                } else {
                    builder.insertChildMenu_atStartOfMenuForIdentifier(&section, id);
                }
            }
            None => builder.insertSiblingMenu_beforeMenuForIdentifier(
                &submenu(label, None, UIMenuOptions::empty(), &elements, mtm),
                window,
            ),
        }
    }
    NEXT.set(first + commands.built.len() as isize);
    MENU.with_borrow_mut(|menu| {
        if let Some(menu) = menu {
            menu.first = first;
            menu.built = commands.built;
        }
    });
}

/// The system's menu that `title` names in one of the languages NSH
/// translates its own menus to (`nsh-core`'s `desktop/menu.json`), as Apple
/// or Microsoft words it: the app's language need not be the iPad's.
fn standard_menu(title: &str) -> Option<&'static UIMenuIdentifier> {
    // SAFETY: UIKit's constants.
    unsafe {
        Some(match &*title.to_lowercase() {
            "file" | "ファイル" | "文件" | "檔案" | "파일" | "archivo" | "fichier" | "ablage"
            | "datei" | "arquivo" | "файл" => UIMenuFile,
            "edit" | "編集" | "编辑" | "編輯" | "편집" | "edición" | "editar" | "édition"
            | "bearbeiten" | "правка" | "modifica" => UIMenuEdit,
            "format" | "フォーマット" | "書式" | "格式" | "포맷" | "서식" | "formato"
            | "formatar" | "формат" => UIMenuFormat,
            "view" | "表示" | "显示" | "查看" | "顯示方式" | "檢視" | "보기" | "visualización"
            | "ver" | "présentation" | "affichage" | "darstellung" | "ansicht" | "visualizar"
            | "exibir" | "вид" | "vista" | "visualizza" => UIMenuView,
            "window" | "ウインドウ" | "窗口" | "視窗" | "윈도우" | "ventana" | "fenêtre"
            | "fenster" | "janela" | "окно" | "finestra" => UIMenuWindow,
            "help" | "ヘルプ" | "帮助" | "輔助說明" | "說明" | "도움말" | "ayuda" | "aide"
            | "hilfe" | "ajuda" | "справка" | "aiuto" | "guida" => UIMenuHelp,
            _ => return None,
        })
    }
}

/// Gives the system's `menu` the app's title for it, so that the bar reads in
/// the app's language.
fn retitle(builder: &ProtocolObject<dyn UIMenuBuilder>, menu: &UIMenu, title: &str) {
    let id = menu.identifier();
    let titled = UIMenu::menuWithTitle_image_identifier_options_children(
        &NSString::from_str(title),
        menu.image().as_deref(),
        Some(&id),
        menu.options(),
        &menu.children(),
        builder.mtm(),
    );
    builder.replaceMenuForIdentifier_withMenu(&id, &titled);
}

/// Whether an item of `items`, or of a menu in them, has a role `is` takes.
fn has_role(items: &[MenuItem], is: fn(MenuRole) -> bool) -> bool {
    items.iter().any(|item| match item {
        MenuItem::Action(action) => action.role.is_some_and(is),
        MenuItem::Submenu { items, .. } => has_role(items, is),
        MenuItem::Separator => false,
    })
}

/// The commands of a menu being built.
struct Commands {
    mtm: MainThreadMarker,
    first: isize,
    built: Vec<MenuAction>,
    /// The shortcuts the app's items have so far.
    shortcuts: HashSet<Shortcut>,
}

impl Commands {
    /// The elements of `items`, separators making groups of them.
    fn elements(&mut self, items: &[MenuItem], enabled: bool) -> Vec<Retained<UIMenuElement>> {
        let mut groups = vec![Vec::new()];
        for item in items {
            let element = match item {
                MenuItem::Separator => {
                    groups.push(Vec::new());
                    continue;
                }
                MenuItem::Action(action) => self.command(action, enabled),
                MenuItem::Submenu {
                    label,
                    enabled: own,
                    items,
                    symbol,
                    ..
                } => {
                    let elements = self.elements(items, enabled && *own);
                    (!elements.is_empty()).then(|| {
                        let none = UIMenuOptions::empty();
                        Retained::into_super(submenu(
                            label,
                            symbol.as_deref(),
                            none,
                            &elements,
                            self.mtm,
                        ))
                    })
                }
            };
            groups.last_mut().expect("a group").extend(element);
        }
        groups.retain(|group| !group.is_empty());
        if groups.len() == 1 {
            return groups.remove(0);
        }
        groups
            .iter()
            .map(|group| {
                let inline = UIMenuOptions::DisplayInline;
                Retained::into_super(submenu("", None, inline, group, self.mtm))
            })
            .collect()
    }

    fn command(&mut self, action: &MenuAction, enabled: bool) -> Option<Retained<UIMenuElement>> {
        if action
            .role
            .is_some_and(|role| role != MenuRole::About || action.id == 0)
        {
            return None;
        }
        let mut action = action.clone();
        action.enabled &= enabled;
        let title = match (action.label.as_str(), action.role) {
            ("", Some(role)) => role.label(),
            (label, _) => label,
        };
        let title = NSString::from_str(title);
        let image = action.symbol.as_deref().and_then(system_image);
        let number = NSNumber::new_isize(self.first + self.built.len() as isize);
        let key = action
            .shortcut
            // The dev host's Cmd+R reloads, whatever the app's menu has.
            .filter(|s| !(cfg!(feature = "dev") && reloads(s)))
            .and_then(|s| Some((s, input(s.key)?)))
            .filter(|(s, _)| self.shortcuts.insert(*s));
        // SAFETY: `AppDelegate` implements the action; the property list is
        // a number.
        let command: Retained<UICommand> = unsafe {
            match key {
                Some((shortcut, input)) => Retained::into_super(
                    UIKeyCommand::commandWithTitle_image_action_input_modifierFlags_propertyList(
                        &title,
                        image.as_deref(),
                        sel!(nshApplicationMenu:),
                        &input,
                        flags(&shortcut),
                        Some(&number),
                        self.mtm,
                    ),
                ),
                None => UICommand::commandWithTitle_image_action_propertyList(
                    &title,
                    image.as_deref(),
                    sel!(nshApplicationMenu:),
                    Some(&number),
                    self.mtm,
                ),
            }
        };
        let mut attributes = UIMenuElementAttributes::empty();
        if !action.enabled {
            attributes |= UIMenuElementAttributes::Disabled;
        }
        if action.destructive {
            attributes |= UIMenuElementAttributes::Destructive;
        }
        command.setAttributes(attributes);
        if action.checked == Some(true) {
            command.setState(UIMenuElementState::On);
        }
        self.built.push(action);
        Some(Retained::into_super(command))
    }

    /// Takes out of the system's `menu` the commands whose shortcut an item
    /// of the app has: UIKit would run the system's.
    fn free_shortcuts(&self, builder: &ProtocolObject<dyn UIMenuBuilder>, menu: &UIMenu) {
        let mut taken = false;
        for element in menu.children().iter() {
            if let Some(nested) = element.downcast_ref::<UIMenu>() {
                self.free_shortcuts(builder, nested);
            }
            taken |= takes(&self.shortcuts, &element);
        }
        if !taken {
            return;
        }
        let shortcuts = self.shortcuts.clone();
        let children = RcBlock::new(move |children: NonNull<NSArray<UIMenuElement>>| {
            // SAFETY: UIKit's array, alive for the call.
            let children = unsafe { children.as_ref() };
            let kept: Vec<_> = children
                .iter()
                .filter(|element| !takes(&shortcuts, element))
                .collect();
            let kept = NSArray::from_retained_slice(&kept);
            NonNull::new(Retained::autorelease_ptr(kept)).expect("an array")
        });
        // SAFETY: the block returns an autoreleased array.
        unsafe {
            builder.replaceChildrenOfMenuForIdentifier_fromChildrenBlock(
                &menu.identifier(),
                &children,
            );
        }
    }
}

/// Whether `element` is a command with one of `shortcuts`.
fn takes(shortcuts: &HashSet<Shortcut>, element: &UIMenuElement) -> bool {
    let Some(command) = element.downcast_ref::<UIKeyCommand>() else {
        return false;
    };
    let Some(key) = command.input().map(|input| input.to_string()) else {
        return false;
    };
    let held = command.modifierFlags();
    shortcuts
        .iter()
        .any(|shortcut| same_key(shortcut, &key, held))
}

/// Whether `shortcut` is the keystroke of a system command for `key` with
/// `held`. The system names some keys by what Shift types (`{` with Command
/// is Command+Shift+[, `+` is Command+=).
fn same_key(shortcut: &Shortcut, key: &str, held: UIKeyModifierFlags) -> bool {
    let wanted = flags(shortcut);
    if input(shortcut.key).is_some_and(|input| input.to_string().eq_ignore_ascii_case(key)) {
        return wanted == held;
    }
    let shift = UIKeyModifierFlags::Shift;
    let typed = |c| key.chars().eq([shifted(c)]) && (shortcut.shift || c == '=');
    matches!(shortcut.key, Key::Char(c) if typed(c))
        && wanted.difference(shift) == held.difference(shift)
}

fn reloads(shortcut: &Shortcut) -> bool {
    shortcut.key == Key::Char('r') && flags(shortcut) == UIKeyModifierFlags::Command
}

fn flags(shortcut: &Shortcut) -> UIKeyModifierFlags {
    let mut flags = UIKeyModifierFlags::empty();
    for (held, flag) in [
        (shortcut.ctrl, UIKeyModifierFlags::Control),
        (shortcut.alt, UIKeyModifierFlags::Alternate),
        (shortcut.shift, UIKeyModifierFlags::Shift),
        (shortcut.meta, UIKeyModifierFlags::Command),
    ] {
        if held {
            flags |= flag;
        }
    }
    flags
}

/// `UIKeyCommand.input` for `key`; `None` for one UIKit has no name for: its
/// item shows no shortcut.
fn input(key: Key) -> Option<Retained<NSString>> {
    let text = |text: &str| Some(NSString::from_str(text));
    // SAFETY: UIKit's constants.
    unsafe {
        match key {
            Key::Char(c) => text(c.encode_utf8(&mut [0; 4])),
            Key::Space => text(" "),
            Key::Enter => text("\r"),
            Key::Tab => text("\t"),
            Key::Backspace => text("\u{8}"),
            Key::Escape => Some(UIKeyInputEscape.retain()),
            Key::Delete => Some(UIKeyInputDelete.retain()),
            Key::Up => Some(UIKeyInputUpArrow.retain()),
            Key::Down => Some(UIKeyInputDownArrow.retain()),
            Key::Left => Some(UIKeyInputLeftArrow.retain()),
            Key::Right => Some(UIKeyInputRightArrow.retain()),
            Key::Home => Some(UIKeyInputHome.retain()),
            Key::End => Some(UIKeyInputEnd.retain()),
            Key::PageUp => Some(UIKeyInputPageUp.retain()),
            Key::PageDown => Some(UIKeyInputPageDown.retain()),
            // `UIKeyInputF1` and on, by value.
            Key::F(n @ 1..=12) => text(&format!("UIKeyInputF{n}")),
            Key::F(_) | Key::Insert | Key::PrintScreen => None,
        }
    }
}

fn submenu(
    title: &str,
    symbol: Option<&str>,
    options: UIMenuOptions,
    children: &[Retained<UIMenuElement>],
    mtm: MainThreadMarker,
) -> Retained<UIMenu> {
    let identifier: Option<&UIMenuIdentifier> = None;
    UIMenu::menuWithTitle_image_identifier_options_children(
        &NSString::from_str(title),
        symbol.and_then(system_image).as_deref(),
        identifier,
        options,
        &NSArray::from_retained_slice(children),
        mtm,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shortcut(text: &str) -> Shortcut {
        Shortcut::parse(text, true).unwrap()
    }

    /// The system names Command+Shift+[ `{` and Command+= `+`; an app's
    /// shortcut for the same keys takes them, and only them.
    #[test]
    fn a_shortcut_takes_the_systems_key() {
        let command = UIKeyModifierFlags::Command;
        let shift = UIKeyModifierFlags::Shift;
        assert!(same_key(&shortcut("mod+f"), "f", command));
        assert!(!same_key(
            &shortcut("mod+f"),
            "f",
            command | UIKeyModifierFlags::Alternate
        ));
        assert!(!same_key(&shortcut("mod+shift+z"), "z", command));
        assert!(same_key(&shortcut("mod+shift+z"), "z", command | shift));
        assert!(same_key(&shortcut("mod+shift+["), "{", command));
        assert!(same_key(&shortcut("mod+plus"), "+", command));
        assert!(!same_key(&shortcut("mod+["), "{", command));
    }

    #[test]
    fn a_title_names_the_systems_menu_in_any_language() {
        // SAFETY: UIKit's constants.
        let (file, view) = unsafe { (UIMenuFile, UIMenuView) };
        for (title, menu) in [
            ("File", Some(file)),
            ("文件", Some(file)),
            ("Ablage", Some(file)),
            ("查看", Some(view)),
            ("Présentation", Some(view)),
            ("Go", None),
            ("", None),
        ] {
            assert_eq!(standard_menu(title), menu, "{title}");
        }
    }

    #[test]
    fn keys_uikit_has_no_name_for_show_no_shortcut() {
        assert_eq!(input(Key::Char(',')).unwrap().to_string(), ",");
        assert_eq!(input(Key::F(5)).unwrap().to_string(), "UIKeyInputF5");
        assert!(input(Key::F(13)).is_none());
        assert!(input(Key::Insert).is_none());
    }
}
