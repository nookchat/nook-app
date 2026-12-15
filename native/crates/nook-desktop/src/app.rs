//! The window's root: which space and channel are shown, the dialogs, and the bridge that brings
//! what the core hears onto the drawing thread.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{div, prelude::*, px, App, Context, Entity, FocusHandle, Focusable, FollowMode, FontWeight, ListAlignment, ListOffset, ListState, SharedString, Subscription, Task, Window};
use nook_core::book::{add_server, default_server, known_servers, new_space_server, set_default_server};
use nook_core::log::Message;
use nook_core::me;
use nook_core::notice::{self, Notice, SpaceNotice};
use nook_core::registry;
use nook_core::room::{new_secret, parse_link};
use nook_core::server::server_url;
use nook_core::space::{OpenSpace, Space};

use crate::theme::{theme, SANS};
use crate::widgets::input::{InputEvent, TextInput};

gpui::actions!(nook, [ToggleMute, ToggleDeafen, ToggleShare, LeaveVoice, Search, CopyPicked, Quit]);

/// The shortcuts the web app has, with its keys: they work anywhere in the window, even while
/// typing, since each needs Ctrl (Command on a Mac).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        gpui::KeyBinding::new(crate::secondary!("shift-m"), ToggleMute, None),
        gpui::KeyBinding::new(crate::secondary!("shift-d"), ToggleDeafen, None),
        gpui::KeyBinding::new(crate::secondary!("shift-s"), ToggleShare, None),
        gpui::KeyBinding::new(crate::secondary!("k"), Search, None),
        // A text box with something picked in it copies that first.
        gpui::KeyBinding::new(crate::secondary!("c"), CopyPicked, None),
        gpui::KeyBinding::new("ctrl-insert", CopyPicked, None),
    ]);
    // A Mac app quits from its menu, or with Command-Q.
    #[cfg(target_os = "macos")]
    {
        cx.bind_keys([gpui::KeyBinding::new("cmd-q", Quit, None)]);
        cx.on_action(|_: &Quit, cx| {
            nook_core::registry::stop_all();
            cx.quit();
        });
        cx.set_menus([gpui::Menu { name: "Nook".into(), items: vec![gpui::MenuItem::action("Quit Nook", Quit)], disabled: false }]);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Home,
    Space(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Dialog {
    Join,
    /// A link to a locked space: its password.
    Password { secret: String, server: String },
    Make,
    Settings,
    NewChannel { voice: bool },
    Topic,
    Invite,
    LeaveSpace,
    Profile(String),
    NewNote,
    StatusWords,
    Poll,
    RenameNote,
    DeleteNote,
    NewBoard,
    RenameBoard,
    DeleteBoard,
    /// Words, or a sticky note, on the open whiteboard.
    BoardWords,
    DeleteAccount,
    /// A code for a new device to become this account.
    LinkDevice,
    /// The recovery key just made.
    RecoveryKey,
    SaveBackup,
    /// `about`: what it costs, worked out as it opens.
    LogOut { about: String },
}

/// What the message list is drawing, so it is only rebuilt when that changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub room: String,
    /// A channel's name, or `@` and a person's key for direct messages.
    pub channel: String,
    pub count: usize,
    pub newest: String,
    pub generation: u64,
}

pub struct NookApp {
    pub page: Page,
    /// The channel picked in each space.
    pub picked: HashMap<String, String>,
    pub dialog: Option<Dialog>,
    pub composer: Entity<TextInput>,
    pub welcome_name: Entity<TextInput>,
    pub welcome_server: Entity<TextInput>,
    pub field_a: Entity<TextInput>,
    pub field_b: Entity<TextInput>,
    pub list: ListState,
    /// The thread the panel last drew, and how many messages were in it.
    pub thread_drawn: (String, usize),
    pub shown: Shown,
    pub messages: Arc<Vec<Arc<Message>>>,
    pub by_id: HashMap<String, usize>,
    /// The text picked with the mouse, to copy.
    pub select: crate::select::Select,
    pub busy: Option<String>,
    pub error: Option<String>,
    pub toast: Option<(String, u64)>,
    pub reply: Option<Arc<Message>>,
    pub editing: Option<String>,
    pub open_spoilers: HashSet<(String, usize)>,
    /// Messages in channels marked NSFW whose pictures somebody here clicked to see.
    pub unveiled: HashSet<String>,
    pub show_members: bool,
    /// The menu under the space's name is open.
    pub space_menu: bool,
    /// The screens on the stage, as gpui holds their pictures.
    pub stage: crate::stage::Shown,
    pub cameras: crate::cameras::Cameras,
    /// The note open, and the box its markdown is written in.
    pub open_note: Option<crate::notes::OpenNote>,
    /// The space last told where the cursor is in a note.
    pub note_cursor_room: Option<String>,
    pub open_board: Option<crate::whiteboard::OpenBoard>,
    /// Adding to the soundboard and keeping it, and where its waves were last drawn.
    pub board: crate::sound_maker::Board,
    /// The soundboard is open above its button. And when it last closed, so the press on the
    /// button that closed it does not open it again.
    pub sound_menu: bool,
    pub sound_menu_closed: Option<std::time::Instant>,
    /// The most a video in the viewer is wide: what the screen can show.
    pub viewer_width: u32,
    /// Where each list is scrolled to, kept while it is not drawn.
    pub scrolls: HashMap<&'static str, gpui::ScrollHandle>,
    /// Where the status menu opened, while it is open.
    pub status_menu: Option<gpui::Point<gpui::Pixels>>,
    pub space_settings: Option<crate::space_settings::SpaceSettings>,
    /// Somebody ringing, with the ringtone playing.
    pub ring: Option<crate::calls::Ring>,
    pub voice_notes: crate::voice_notes::VoiceNotes,
    pub recording_clips: crate::clips::Clips,
    pub wave_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    pub overview_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    pub note_editor: Entity<TextInput>,
    /// How far the reading side of a note is scrolled: it goes along with the writing side.
    pub note_reader: gpui::ScrollHandle,
    /// The GIF picker, while open, and what is typed to look for.
    pub gifs: Option<crate::gif::GifPicker>,
    pub gif_search: Entity<TextInput>,
    gif_typed: u64,
    /// The conversation open on Home: its space's room and the other person's key.
    pub home_dm: Option<(String, String)>,
    pub home_join: Entity<TextInput>,
    /// The menu to pick a screen or window to share, while open.
    pub share_menu: Option<crate::share::ShareMenu>,
    pub share_generation: u64,
    pub share_thumbs: crate::stage::Shown,
    /// A picture or video open over the window.
    pub viewer: Option<crate::viewer::Viewer>,
    pub viewer_focus: FocusHandle,
    /// Frames of the videos playing, as gpui holds them.
    pub frames: crate::viewer::Frames,
    /// Clips linked in messages, playing in the chat, by address.
    pub clips: std::collections::HashMap<String, crate::viewer::ClipState>,
    /// The settings page, while it is open.
    pub settings: crate::settings::SettingsState,
    pub picker_for: Option<String>,
    /// The panel at the right in place of the people: search, pins, threads.
    pub side: Option<crate::side::Side>,
    /// A message to bring into view once its channel shows.
    pub jump: Option<String>,
    pub search_input: Entity<TextInput>,
    pub thread_composer: Entity<TextInput>,
    /// The names to pick from over a message box, after an @.
    pub suggest: Option<crate::mentions::Suggest>,
    /// The emoji picker, while it is open, and what it is for.
    pub emoji_for: Option<crate::emoji::EmojiFor>,
    pub emoji_search: Entity<TextInput>,
    pub emoji_group: usize,
    /// Files waiting to go with the next message.
    pub outbox: Vec<crate::outbox::Pending>,
    pub outbox_seq: u64,
    /// Files being read and made ready for it.
    pub preparing: usize,
    /// Messages whose files are on their way up, or did not make it.
    pub sending: Vec<crate::outbox::Sending>,
    /// Files saved from messages, by the file's id.
    pub downloads: std::collections::HashMap<String, crate::outbox::Download>,
    /// Voice messages on their way up.
    pub uploading: usize,
    /// The window is in front: what it shows needs no notification.
    pub window_active: bool,
    /// Where this device stood in voice at the last change, for the sounds of the next.
    pub voice_was: crate::cues::VoiceSnap,
    /// Asking whether to turn notifications on, shown once.
    pub notify_offer: bool,
    pub welcomed: bool,
    /// The template a new space starts from, and whether a Discord one is on its way.
    pub make_template: &'static str,
    /// The open profile draws again each second while a song plays in it.
    pub profile_ticking: bool,
    pub deleting_account: bool,
    /// The slide of the tour somebody new is on, before they pick a name.
    pub tour_at: Option<usize>,
    pub getting_template: bool,
    /// What came with the update, while it shows.
    pub whats_new: Option<crate::whats_new::WhatsNew>,
    /// The welcome is on "I have an account".
    pub has_account: bool,
    pub link_input: Entity<TextInput>,
    /// The code this device shows while it waits to be linked.
    pub waiting: Option<nook_core::link::Waiting>,
    pub linking: crate::linking::Linking,
    /// The account the Electron app has on this computer, while there is none here.
    pub found: Option<nook_core::import::Found>,
    /// It is offered before the tour, until it is turned down.
    pub offer_found: bool,
    /// The account came over from the Electron app, and this person has yet to be told.
    pub came_over: bool,
    /// The Electron app is still installed, and signed in as the same person.
    pub old_app_is_me: bool,
    pub generation: u64,
    pub focus: FocusHandle,
    toast_seq: u64,
    _tasks: Vec<Task<()>>,
    _subs: Vec<Subscription>,
    listener: u64,
}

impl Drop for NookApp {
    fn drop(&mut self) {
        notice::unlisten(self.listener);
    }
}

impl NookApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            let mut i = TextInput::new(cx, "Message").multiline();
            i.max_len = Some(4000);
            i
        });
        let welcome_name = cx.new(|cx| {
            let mut i = TextInput::new(cx, "Your name");
            i.max_len = Some(32);
            i
        });
        let welcome_server = cx.new(|cx| TextInput::new(cx, "https://your-server.example"));
        let field_a = cx.new(|cx| TextInput::new(cx, ""));
        let note_editor = cx.new(|cx| {
            let mut i = TextInput::new(cx, "# A heading\n\nWrite in markdown. Everybody in this space can read and change it.").multiline();
            i.max_len = Some(60_000);
            i.page = true;
            i
        });
        let gif_search = cx.new(|cx| TextInput::new(cx, "Search GIFs"));
        let home_join = cx.new(|cx| TextInput::new(cx, "Paste an invite link or code"));
        let link_input = cx.new(|cx| TextInput::new(cx, "Paste a link, or type a code"));
        let field_b = cx.new(|cx| TextInput::new(cx, ""));
        let emoji_search = cx.new(|cx| TextInput::new(cx, "Find an emoji"));
        let search_input = cx.new(|cx| TextInput::new(cx, "Search this space"));
        let thread_composer = cx.new(|cx| {
            let mut i = TextInput::new(cx, "Reply in the thread").multiline();
            i.max_len = Some(4000);
            i
        });

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&composer, window, |this, _, event: &InputEvent, window, cx| this.on_composer(event, window, cx)));
        subs.push(cx.subscribe_in(&gif_search, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::Changed => {
                // A search is for all the GIFs there are, a short pause after the typing stops.
                if let Some(p) = this.gifs.as_mut() {
                    p.view = crate::gif::GifView::All;
                }
                this.gif_typed += 1;
                let typed = this.gif_typed;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(400)).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.gif_typed == typed {
                            this.find_gifs(cx);
                        }
                    });
                })
                .detach();
            }
            InputEvent::Submit => {
                this.gif_typed += 1;
                this.find_gifs(cx);
            }
            InputEvent::Escape => this.close_gifs(cx),
            _ => {}
        }));
        subs.push(cx.subscribe_in(&note_editor, window, |this, _, event: &InputEvent, _, cx| {
            match event {
                InputEvent::Changed => this.note_typed(cx),
                InputEvent::Scrolled => this.note_scrolled(cx),
                _ => {}
            }
        }));
        subs.push(cx.subscribe_in(&home_join, window, |this, _, event: &InputEvent, window, cx| {
            if *event == InputEvent::Submit {
                this.join_from_home(window, cx)
            }
        }));
        subs.push(cx.subscribe_in(&welcome_name, window, |this, _, event: &InputEvent, window, cx| {
            if *event == InputEvent::Submit {
                this.finish_welcome(window, cx)
            }
        }));
        subs.push(cx.subscribe_in(&welcome_server, window, |this, _, event: &InputEvent, window, cx| {
            if *event == InputEvent::Submit && this.has_account {
                this.take_link(cx)
            } else if *event == InputEvent::Submit {
                this.finish_welcome(window, cx)
            }
        }));
        subs.push(cx.subscribe_in(&link_input, window, |this, _, event: &InputEvent, _, cx| {
            if *event == InputEvent::Submit {
                this.take_link(cx)
            }
        }));
        subs.push(cx.subscribe_in(&field_a, window, |this, _, event: &InputEvent, window, cx| this.on_dialog_field(event, window, cx)));
        subs.push(cx.subscribe_in(&emoji_search, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Changed => cx.notify(),
            InputEvent::Escape => this.close_emoji(window, cx),
            InputEvent::Submit => {
                let query = this.emoji_search.read(cx).text().to_string();
                if let Some(first) = crate::emoji::find(&query).first() {
                    this.pick_emoji(first, window, cx);
                }
            }
            _ => {}
        }));
        subs.push(cx.observe_window_activation(window, |this, window, cx| {
            this.window_active = window.is_window_active();
            cx.notify();
        }));
        subs.push(cx.subscribe_in(&search_input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Changed => cx.notify(),
            InputEvent::Escape => this.close_side(window, cx),
            _ => {}
        }));
        subs.push(cx.subscribe_in(&thread_composer, window, |this, _, event: &InputEvent, window, cx| match event {
            _ if this.on_suggest(true, event, cx) => {}
            InputEvent::Submit => this.send_in_thread(cx),
            InputEvent::Escape => this.close_side(window, cx),
            _ => {}
        }));
        subs.push(cx.subscribe_in(&field_b, window, |this, _, event: &InputEvent, window, cx| this.on_dialog_field(event, window, cx)));

        // The core speaks from its own threads: everything it says comes here through a channel.
        let (tx, rx) = async_channel::unbounded::<Notice>();
        let listener = notice::listen(move |n| {
            if let Notice::Space { room, what: SpaceNotice::Data { from, raw } } = n {
                // Typing and note cursors show on the screen, so they go on to the window; a sound
                // only plays.
                if !crate::typing::heard(room, from, raw) && !crate::note_cursors::heard(room, from, raw) {
                    crate::sounds::heard(room, from, raw);
                    return;
                }
            }
            let _ = tx.try_send(n.clone());
        });
        let bridge = cx.spawn(async move |this, cx| {
            while let Ok(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                if this.update(cx, |this, cx| this.on_notices(batch, cx)).is_err() {
                    break;
                }
            }
        });
        // A picture or a link card came: the rows it changes are measured again.
        let arrived = crate::media::listen();
        // Files on their way: how far they are is drawn again, and no row changes its height.
        let moving = crate::transfers::listen();
        cx.spawn(async move |this, cx| {
            while moving.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let media = cx.spawn(async move |this, cx| {
            while arrived.recv().await.is_ok() {
                while arrived.try_recv().is_ok() {}
                if this
                    .update(cx, |this, cx| {
                        this.list.remeasure();
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        // Times shown as "5m" move on, and a space that was syncing settles: a quiet redraw.
        // Who is typing fades after a few seconds: the window looks again while anybody is.
        let typists = cx.spawn(async move |this, cx| {
            let mut was = false;
            loop {
                cx.background_executor().timer(Duration::from_millis(1000)).await;
                let now = crate::typing::any();
                // Your status, also as it changes on your other devices.
                crate::status::tell_all();
                // The tray's dot: what would have notified you, as the Electron app counts it.
                let loud: usize = registry::all().iter().map(|s| { let (_, mentions, direct) = s.unread(|c| crate::notify::channel_muted(&s.room.id, c)); mentions + direct }).sum();
                crate::tray::set_unread(loud as u32);
                if (now || was) && this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
                was = now;
            }
        });
        let tick = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(30)).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        });

        // Every space gets its voice, and while this device is in voice, who is talking is
        // looked at often.
        let voice = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            for space in registry::all() {
                if space.voice.lock().is_none() {
                    nook_media::voice::attach(&space);
                }
            }
            if nook_media::voice::in_voice().is_some() && this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        });

        // Quit Nook, from the tray.
        let tray_events = crate::tray::events();
        let tray_task = cx.spawn(async move |_, cx| {
            while let Ok(crate::tray::Event::Quit) = tray_events.recv().await {
                crate::tray::remove();
                registry::stop_all();
                let _ = cx.update(|cx| cx.quit());
            }
        });

        // Where your cursor is in an open note, for the others in it.
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
            if this.update_in(cx, |this, window, cx| this.tell_note_cursor(window, cx)).is_err() {
                break;
            }
        })
        .detach();

        // What you play or listen to changed: Settings shows it.
        let activity = crate::activity::changes();
        cx.spawn_in(window, async move |this, cx| {
            while activity.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();

        // A notification clicked: its space and channel open, and the window comes to the front.
        let clicked = crate::notify::clicks();
        let opened = cx.spawn_in(window, async move |this, cx| {
            while let Ok(target) = clicked.recv().await {
                let gone = this
                    .update_in(cx, |this, window, cx| {
                        crate::tray::bring_back();
                        window.activate_window();
                        if registry::get(&target.room).is_some() {
                            this.go(Page::Space(target.room.clone()), window, cx);
                            this.pick_channel(target.channel.clone(), window, cx);
                        }
                    })
                    .is_err();
                if gone {
                    break;
                }
            }
        });

        // A new frame of a video: drawn with the window's next one. Waiting here too would show it late.
        let video_frames = crate::viewer::frames();
        let videos = cx.spawn(async move |this, cx| {
            while video_frames.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });

        // A new picture of a shared screen: drawn with the window's next one. Waiting here too would show it late.
        let (pictures_tx, pictures) = async_channel::bounded::<()>(1);
        nook_media::screen::on_picture(move || {
            let _ = pictures_tx.try_send(());
        });
        let screens = cx.spawn(async move |this, cx| {
            while pictures.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });

        let welcomed = me::name_chosen() && !known_servers().is_empty();
        if welcomed {
            nook_core::rt::spawn(registry::load());
        }
        let focus = cx.focus_handle();
        let came_over = welcomed && crate::came_over::untold();
        let found = (!welcomed).then(nook_core::import::electron_account).flatten();
        let offer_found = found.is_some() && !crate::came_over::turned_down();
        // An account that came over with its name, but no server to meet on.
        let named = !welcomed && me::name_chosen();
        if named {
            welcome_name.update(cx, |f, cx| f.set_text(me::display_name(), cx));
        }
        if came_over || offer_found {
            // Enter goes on.
            window.focus(&focus, cx);
        } else {
            let first = if welcomed { &composer } else { &welcome_name };
            crate::widgets::input::focus(first, window, cx);
        }
        if welcomed && crate::came_over::old_app_installed() {
            cx.spawn(async move |this, cx| {
                let same = cx.background_executor().spawn(async { nook_core::import::electron_is_me() }).await;
                let _ = this.update(cx, |this, cx| {
                    this.old_app_is_me = same;
                    cx.notify();
                });
            })
            .detach();
        }
        Self {
            page: Page::Home,
            picked: HashMap::new(),
            dialog: None,
            composer,
            welcome_name,
            welcome_server,
            field_a,
            field_b,
            list: ListState::new(0, ListAlignment::Bottom, px(800.)),
            thread_drawn: Default::default(),
            shown: Shown::default(),
            messages: Arc::new(Vec::new()),
            by_id: HashMap::new(),
            select: Default::default(),
            busy: None,
            error: None,
            toast: None,
            reply: None,
            editing: None,
            open_spoilers: HashSet::new(),
            unveiled: HashSet::new(),
            show_members: false,
            space_menu: false,
            stage: Default::default(),
            open_note: None,
            note_cursor_room: None,
            open_board: None,
            board: Default::default(),
            sound_menu: false,
            sound_menu_closed: None,
            viewer_width: 2560,
            scrolls: HashMap::new(),
            status_menu: None,
            space_settings: None,
            ring: None,
            voice_notes: Default::default(),
            recording_clips: Default::default(),
            cameras: Default::default(),
            wave_bounds: None,
            overview_bounds: None,
            note_editor,
            note_reader: gpui::ScrollHandle::new(),
            gifs: None,
            gif_search,
            gif_typed: 0,
            home_dm: None,
            home_join,
            share_menu: None,
            share_generation: 0,
            share_thumbs: Default::default(),
            viewer: None,
            viewer_focus: cx.focus_handle(),
            frames: Default::default(),
            clips: Default::default(),
            settings: Default::default(),
            picker_for: None,
            side: None,
            jump: None,
            search_input,
            thread_composer,
            suggest: None,
            emoji_for: None,
            emoji_search,
            emoji_group: 0,
            outbox: Vec::new(),
            outbox_seq: 0,
            preparing: 0,
            sending: Vec::new(),
            downloads: Default::default(),
            uploading: 0,
            window_active: true,
            voice_was: Default::default(),
            notify_offer: crate::notify::should_offer(),
            welcomed,
            make_template: "scratch",
            profile_ticking: false,
            deleting_account: false,
            tour_at: (!welcomed && !named).then_some(0),
            getting_template: false,
            whats_new: None,
            has_account: false,
            link_input,
            waiting: None,
            linking: Default::default(),
            found,
            offer_found,
            came_over,
            old_app_is_me: false,
            generation: 0,
            focus,
            toast_seq: 0,
            _tasks: vec![bridge, typists, tick, media, voice, screens, opened, videos, tray_task],
            _subs: subs,
            listener,
        }
    }

    fn on_notices(&mut self, batch: Vec<Notice>, cx: &mut Context<Self>) {
        for n in &batch {
            if let Notice::Space { room, what: SpaceNotice::Fresh(ids) } = n {
                if let Some(space) = registry::get(room) {
                    crate::typing::done(&space, ids);
                    let shown = self.page == Page::Space(room.clone());
                    // Looking at Nook: what is in front of you, or "" for elsewhere in the app.
                    let looking = self.window_active.then(|| if shown { self.channel_in(&space) } else { String::new() });
                    crate::notify::consider(&space, ids, shown, looking.as_deref());
                }
            }
            if let Notice::Space { what: SpaceNotice::Voice | SpaceNotice::Peers, .. } = n {
                let now = crate::cues::voice_snap();
                for cue in crate::cues::voice_cues(&self.voice_was, &now) {
                    crate::cues::play(cue);
                }
                self.voice_was = now;
            }
            if let Notice::Space { room, what: SpaceNotice::Call } = n {
                self.calls_changed(room, cx);
            }
            if let Notice::Space { room, what: SpaceNotice::Refused(_) } = n {
                if self.page == Page::Space(room.clone()) {
                    self.say("You can't come into that space any more.", cx);
                }
            }
            if *n == Notice::AccountDeleted {
                self.welcomed = false;
                self.page = Page::Home;
            }
        }
        self.generation += 1;
        cx.notify();
    }

    /// Asked once on each device: notifications are off until somebody says yes.
    fn render_notify_offer(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        div()
            .absolute()
            // Over the talk, clear of the buttons at the top and the message box.
            .bottom(px(96.))
            .right(px(20.))
            .w(px(380.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .rounded(px(14.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(crate::widgets::icon("bell", 18., t.accent_text))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(15.)).child("Turn on notifications?")),
            )
            .child(
                div()
                    .text_size(px(13.5))
                    .line_height(px(19.))
                    .text_color(t.text_secondary)
                    .child("Get a notification when somebody mentions you or messages you, while Nook is in the background. You can change this in Settings, Notifications."),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(crate::widgets::button("notify-later", "Not now", crate::widgets::Kind::Ghost, cx).on_click(cx.listener(|this, _, _, cx| {
                        crate::notify::set_enabled(false);
                        this.notify_offer = false;
                        cx.notify();
                    })))
                    .child(crate::widgets::button("notify-on", "Turn on", crate::widgets::Kind::Primary, cx).on_click(cx.listener(|this, _, _, cx| {
                        this.notify_offer = false;
                        this.turn_on_notifications(cx);
                    }))),
            )
            .into_any_element()
    }

    /// Turns notifications on, and shows one, so this device is seen to show them.
    pub fn turn_on_notifications(&mut self, cx: &mut Context<Self>) {
        crate::notify::set_enabled(true);
        if crate::notify::blocked_by_windows() {
            self.say("Windows has notifications turned off for Nook. Turn them on in Windows Settings.", cx);
            crate::notify::open_windows_settings();
        } else {
            crate::notify::show("Notifications are on".into(), "You'll hear from Nook when somebody mentions you or messages you.".into(), None);
        }
        cx.notify();
    }

    /// A short note at the foot of the window that goes by itself.
    pub fn say(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.toast_seq += 1;
        let seq = self.toast_seq;
        self.toast = Some((text.into(), seq));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(3200)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.as_ref().is_some_and(|t| t.1 == seq) {
                    this.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn space(&self) -> Option<Arc<Space>> {
        match &self.page {
            Page::Space(room) => registry::get(room),
            Page::Home => self.home_dm.as_ref().and_then(|(room, _)| registry::get(room)),
        }
    }

    /// Goes into a voice channel: the microphone opens, and a call starts to each person there.
    pub fn join_voice(&mut self, space: Arc<Space>, channel: String, cx: &mut Context<Self>) {
        if nook_media::voice::voice_of(&space.room.id).and_then(|v| nook_core::space::VoiceLink::channel(&*v)).as_deref() == Some(channel.as_str()) {
            return;
        }
        let joining = cx.background_executor().spawn(async move { space.join_voice(&channel) });
        cx.spawn(async move |this, cx| {
            if let Err(err) = joining.await {
                let _ = this.update(cx, |this, cx| this.say(err, cx));
            }
        })
        .detach();
    }

    pub fn leave_voice(&mut self, cx: &mut Context<Self>) {
        if let Some((room, _)) = nook_media::voice::in_voice() {
            if let Some(space) = registry::get(&room) {
                space.leave_voice();
            }
        }
        cx.notify();
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        if let Some(voice) = nook_media::voice::in_voice().and_then(|(room, _)| nook_media::voice::voice_of(&room)) {
            voice.set_muted(!voice.muted());
        }
        cx.notify();
    }

    pub fn toggle_deafen(&mut self, cx: &mut Context<Self>) {
        if let Some(voice) = nook_media::voice::in_voice().and_then(|(room, _)| nook_media::voice::voice_of(&room)) {
            voice.set_deafened(!voice.deafened());
        }
        cx.notify();
    }

    /// The paperclip: the system's file picker, any number of files.
    pub fn pick_files(&mut self, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Send".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = asked.await else { return };
            let _ = this.update(cx, |this, cx| this.add_paths(paths, cx));
        })
        .detach();
    }

    /// Files from the disk, read and made ready off the drawing thread.
    pub fn add_paths(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        if self.space().is_none() || paths.is_empty() {
            return;
        }
        let room = crate::outbox::MOST_FILES.saturating_sub(self.outbox.len() + self.preparing);
        let mut paths: Vec<_> = paths.into_iter().filter(|p| p.is_file()).collect();
        if paths.len() > room {
            paths.truncate(room);
            self.say(format!("A message carries {} files at most.", crate::outbox::MOST_FILES), cx);
        }
        if paths.is_empty() {
            return;
        }
        let asked = paths.len();
        self.preparing += asked;
        cx.notify();
        let first = self.outbox_seq;
        self.outbox_seq += paths.len() as u64;
        let made = cx.background_executor().spawn(async move {
            paths
                .into_iter()
                .enumerate()
                .filter_map(|(i, p)| {
                    let bytes = std::fs::read(&p).ok()?;
                    let name = p.file_name()?.to_string_lossy().to_string();
                    Some(crate::outbox::prepare(first + i as u64, name, bytes))
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let ready = made.await;
            let _ = this.update(cx, |this, cx| {
                this.preparing -= asked;
                if ready.len() < asked {
                    this.say(if asked == 1 { "That file could not be read." } else { "Some of those files could not be read." }, cx);
                }
                this.outbox.extend(ready);
                cx.notify();
            });
        })
        .detach();
    }

    /// A picture (or files) from the clipboard.
    fn paste_files(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        for entry in item.entries() {
            match entry {
                gpui::ClipboardEntry::Image(image) => {
                    let ext = match image.format {
                        gpui::ImageFormat::Jpeg => "jpg",
                        gpui::ImageFormat::Gif => "gif",
                        gpui::ImageFormat::Webp => "webp",
                        gpui::ImageFormat::Bmp => "bmp",
                        _ => "png",
                    };
                    let id = self.outbox_seq;
                    self.outbox_seq += 1;
                    self.preparing += 1;
                    cx.notify();
                    let bytes = image.bytes.clone();
                    let made = cx.background_executor().spawn(async move { crate::outbox::prepare(id, format!("pasted.{ext}"), bytes) });
                    cx.spawn(async move |this, cx| {
                        let ready = made.await;
                        let _ = this.update(cx, |this, cx| {
                            this.preparing -= 1;
                            if this.outbox.len() < crate::outbox::MOST_FILES {
                                this.outbox.push(ready);
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
                gpui::ClipboardEntry::ExternalPaths(paths) => self.add_paths(paths.paths().to_vec(), cx),
                _ => {}
            }
        }
    }

    pub fn drop_pending(&mut self, id: u64, cx: &mut Context<Self>) {
        self.outbox.retain(|p| p.id != id);
        cx.notify();
    }

    /// The files go up, sealed, then the message that carries them.
    fn send_with_files(&mut self, space: Arc<Space>, channel: String, text: String, cx: &mut Context<Self>) {
        if !channel.starts_with('@') {
            let may = {
                let chat = space.chat.lock();
                chat.log.may_talk(&chat.me, &channel)
            };
            if !may {
                self.say("You can't write in this channel.", cx);
                return;
            }
        }
        let files = std::mem::take(&mut self.outbox);
        let reply = self.reply.take().map(|m| m.id.clone());
        self.composer.update(cx, |c, cx| c.clear(cx));
        let id = self.outbox_seq;
        self.outbox_seq += 1;
        self.sending.push(crate::outbox::Sending { id, space, channel, text, reply, files, sent: Default::default(), error: None, task: None });
        self.send_up(id, cx);
    }

    /// Sends what is not up yet of a message's files, then the message. Also how it is tried again.
    pub fn send_up(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(s) = self.sending.iter_mut().find(|s| s.id == id) else { return };
        s.error = None;
        let (server, room, write) = (s.space.server.clone(), s.space.room.id.clone(), s.space.room.write.clone());
        let (files, sent) = (s.files.clone(), s.sent.clone());
        let work = nook_core::rt::spawn(async move {
            let up = sent.lock().len();
            for f in &files[up..] {
                let watch = crate::transfers::watch(f.key());
                let mut att = nook_core::files::send_file_with(&server, &room, &write, &f.name, &f.mime, f.bytes.clone(), f.size, watch.told()).await?;
                att.thumb = f.thumb.clone();
                sent.lock().push(att);
            }
            Ok::<_, String>(())
        });
        s.task = Some(work.abort_handle());
        cx.notify();
        let awake = crate::keep_awake::hold();
        cx.spawn(async move |this, cx| {
            let done = match work.await {
                // Called off: it is out of the list already.
                Err(e) if e.is_cancelled() => return,
                Err(e) => Err(e.to_string()),
                Ok(done) => done,
            };
            drop(awake);
            let _ = this.update(cx, |this, cx| {
                let Some(at) = this.sending.iter().position(|s| s.id == id) else { return };
                if let Err(err) = done {
                    log::warn!("a file did not send: {err}");
                    this.sending[at].error = Some(err);
                    this.say("A file did not send. It waits above the message box.", cx);
                    return;
                }
                let s = &this.sending[at];
                let files = s.sent.lock().clone();
                if let Some(to) = s.channel.strip_prefix('@') {
                    if s.space.write(|c| c.say_direct(to, &s.text, &files)).is_none() {
                        // It stays, with what was written: only the sending is left to try again.
                        this.sending[at].error = Some("They can't get direct messages here yet.".into());
                        cx.notify();
                        return;
                    }
                } else {
                    s.space.write(|c| c.say(&s.text, &s.channel, s.reply.as_deref(), false, false, &files));
                }
                this.sending.remove(at);
                cx.notify();
            });
        })
        .detach();
    }

    /// Calls a message with files off. Its words go back in the message box when that is empty.
    pub fn stop_sending(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(at) = self.sending.iter().position(|s| s.id == id) else { return };
        let s = self.sending.remove(at);
        if let Some(task) = &s.task {
            task.abort();
        }
        let here = self.space().is_some_and(|space| space.room.id == s.space.room.id && self.channel_in(&space) == s.channel);
        if here && !s.text.is_empty() && self.composer.read(cx).text().is_empty() {
            self.composer.update(cx, |c, cx| c.set_text(s.text, cx));
        }
        cx.notify();
    }

    /// Asks for a picture, makes it small and sends it to every space as your picture (or cover).
    pub fn choose_picture(&mut self, cover: bool, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Use this picture".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = asked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let made = std::fs::read(&path)
                .map_err(|_| anyhow::anyhow!("That file could not be read."))
                .and_then(|bytes| if cover { crate::picture::cover_thumb(&bytes) } else { crate::picture::square_thumb(&bytes) });
            let _ = this.update(cx, |this, cx| match made {
                Ok(url) => {
                    this.set_picture(cover, Some(url));
                    this.say(if cover { "Cover changed." } else { "Picture changed." }, cx);
                }
                Err(err) => this.say(err.to_string(), cx),
            });
        })
        .detach();
    }

    /// Your picture (or cover) everywhere: Some sets it, None takes it away.
    pub fn set_picture(&mut self, cover: bool, url: Option<String>) {
        let key = if cover { "nook.cover.v1" } else { "nook.avatar.v1" };
        match &url {
            Some(url) => nook_core::store::store().set(key, url),
            None => nook_core::store::store().remove(key),
        }
        let told = url.unwrap_or_default();
        for space in registry::all() {
            if cover {
                space.announce_picture(None, Some(&told));
            } else {
                space.announce_picture(Some(&told), None);
            }
        }
    }

    /// The channel shown in a space: the one picked, or its first.
    pub fn channel_in(&self, space: &Space) -> String {
        if self.page == Page::Home {
            if let Some((room, key)) = &self.home_dm {
                if *room == space.room.id {
                    return format!("@{key}");
                }
            }
        }
        if let Some(c) = self.picked.get(&space.room.id) {
            if c.starts_with('@') {
                return c.clone();
            }
            let chat = space.chat.lock();
            if chat.log.channels(false).iter().any(|x| x == c) || chat.log.channels(true).iter().any(|x| x == c) {
                return c.clone();
            }
        }
        let chat = space.chat.lock();
        chat.log.channels(false).into_iter().find(|c| chat.log.may_enter(&chat.me, c, false)).unwrap_or_else(|| "general".into())
    }

    pub fn go(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open() {
            self.close_settings(window, cx);
        }
        self.space_settings = None;
        self.space_menu = false;
        self.page = page;
        self.reply = None;
        self.editing = None;
        self.picker_for = None;
        self.composer.update(cx, |c, cx| c.clear(cx));
        crate::widgets::input::focus(&self.composer, window, cx);
        cx.notify();
    }

    pub fn pick_channel(&mut self, channel: String, window: &mut Window, cx: &mut Context<Self>) {
        self.save_note_now(cx);
        self.open_note = None;
        self.open_board = None;
        if let Page::Space(room) = &self.page {
            self.picked.insert(room.clone(), channel);
        }
        self.reply = None;
        self.editing = None;
        self.picker_for = None;
        self.composer.update(cx, |c, cx| c.clear(cx));
        crate::widgets::input::focus(&self.composer, window, cx);
        cx.notify();
    }

    pub fn open_dialog(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        if dialog == Dialog::Settings {
            return self.open_settings(None, window, cx);
        }
        self.error = None;
        self.settings.person_sound_open = false;
        let (a_hint, a_text, b_hint): (&str, String, &str) = match &dialog {
            Dialog::Join => ("Paste an invite link or code", String::new(), ""),
            Dialog::Password { .. } => ("The space's password", String::new(), ""),
            Dialog::Make => {
                self.make_template = "scratch";
                self.getting_template = false;
                ("Name your space", String::new(), "https://discord.new/…")
            }
            Dialog::Settings => ("Your name", me::display_name(), "https://your-server.example"),
            Dialog::NewChannel { .. } => ("new-channel", String::new(), ""),
            Dialog::NewNote | Dialog::NewBoard => ("Untitled", String::new(), ""),
            Dialog::RenameBoard => ("Untitled", self.board_title(), ""),
            Dialog::BoardWords => ("Write something", self.board_writing_words(), ""),
            Dialog::StatusWords => ("Out for lunch", crate::status::mine().text, ""),
            Dialog::Poll => ("Tea or coffee?", String::new(), "Yes, No"),
            Dialog::RenameNote => ("Untitled", self.space().and_then(|s| {
                let id = self.note_in(&s)?;
                s.chat.lock().log.notes().iter().find(|n| n.id == id).map(|n| n.title.clone())
            }).unwrap_or_default(), ""),
            Dialog::Topic => ("What this channel is for", self.space().map(|s| {
                let ch = self.channel_in(&s);
                s.chat.lock().log.channel_list(false).into_iter().find(|c| c.name == ch).map(|c| c.topic).unwrap_or_default()
            }).unwrap_or_default(), ""),
            Dialog::LinkDevice => ("XXXX-XXXX-XXXX", String::new(), ""),
            Dialog::SaveBackup => ("A password for the file", String::new(), ""),
            _ => ("", String::new(), ""),
        };
        let masked = matches!(dialog, Dialog::Password { .. } | Dialog::SaveBackup);
        // Words on a whiteboard can be on more than one line: shift and enter starts one.
        let lines = dialog == Dialog::BoardWords;
        self.field_a.update(cx, |f, cx| {
            f.masked = masked;
            f.multiline = lines;
            f.max_lines = if lines { 6 } else { 12 };
            f.set_placeholder(a_hint.to_string(), cx);
            f.set_text(a_text, cx);
            f.select_all_text(cx);
        });
        self.field_b.update(cx, |f, cx| {
            f.set_placeholder(b_hint.to_string(), cx);
            f.set_text(match dialog {
                Dialog::Settings => default_server(),
                Dialog::Poll => "Yes, No".to_string(),
                _ => String::new(),
            }, cx);
        });
        self.dialog = Some(dialog);
        if a_hint.is_empty() {
            // No field in it to write in: the keys, such as escape, are the window's.
            window.focus(&self.focus, cx);
        } else {
            crate::widgets::input::focus(&self.field_a, window, cx);
        }
        cx.notify();
    }

    pub fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog == Some(Dialog::LinkDevice) {
            self.end_link();
            self.linking.giving = None;
            self.linking.busy = false;
        }
        self.linking.made_key = None;
        self.dialog = None;
        self.error = None;
        // The dialog borrowed the fields of the settings under it.
        if self.settings_open() {
            self.fill_settings_fields(cx);
        }
        crate::widgets::input::focus(&self.composer, window, cx);
        cx.notify();
    }

    fn on_dialog_field(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.linking.locked.is_some() {
            if *event == InputEvent::Submit {
                self.open_locked_backup(cx);
            }
            return;
        }
        if self.dialog.is_none() && self.settings_open() {
            match event {
                InputEvent::Submit => self.settings_submit(window, cx),
                InputEvent::Escape => self.close_settings(window, cx),
                _ => {}
            }
            return;
        }
        match event {
            InputEvent::Submit => self.submit_dialog(window, cx),
            InputEvent::Escape => self.close_dialog(window, cx),
            _ => {}
        }
    }

    pub fn submit_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let a = self.field_a.read(cx).text().trim().to_string();
        let b = self.field_b.read(cx).text().trim().to_string();
        match self.dialog.clone() {
            Some(Dialog::Join) => {
                let Some(link) = parse_link(&a) else {
                    self.error = Some("That isn't an invite link or code.".into());
                    return cx.notify();
                };
                let server = link.server.clone().unwrap_or_else(default_server);
                if server.is_empty() {
                    self.error = Some("The link doesn't name a server, and you haven't picked one.".into());
                    return cx.notify();
                }
                if link.locked {
                    self.open_dialog(Dialog::Password { secret: link.secret, server }, window, cx);
                    return;
                }
                add_server(&server, false);
                self.start(OpenSpace { secret: link.secret, server, ..Default::default() }, window, cx);
            }
            Some(Dialog::Password { secret, server }) => {
                if a.is_empty() {
                    return;
                }
                add_server(&server, false);
                self.start(OpenSpace { secret, server, locked: true, password: a, ..Default::default() }, window, cx);
            }
            Some(Dialog::Make) => {
                let server = new_space_server();
                let server = if server.is_empty() { default_server() } else { server };
                if server.is_empty() {
                    self.error = Some("Add a server in Settings first.".into());
                    return cx.notify();
                }
                let name: String = a.chars().take(48).collect();
                // From a Discord server template: Discord is asked for it first.
                if !b.is_empty() {
                    let code = nook_core::templates::discord_template_code(&b);
                    if code.is_empty() {
                        self.error = Some("That is not a Discord template link. It looks like discord.new/…".into());
                        return cx.notify();
                    }
                    if self.getting_template {
                        return;
                    }
                    self.getting_template = true;
                    self.error = None;
                    cx.notify();
                    let got = cx.background_executor().spawn(async move {
                        let raw = nook_core::rt::wait(nook_core::templates::fetch_discord_template(&code))?;
                        nook_core::templates::setup_from_template(&raw)
                    });
                    cx.spawn_in(window, async move |this, cx| {
                        let got = got.await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.getting_template = false;
                            if this.dialog != Some(Dialog::Make) {
                                return;
                            }
                            match got {
                                Ok(setup) => {
                                    let name = if name.is_empty() { setup.name.clone() } else { name };
                                    let setup = std::sync::Arc::new(setup);
                                    let apply: std::sync::Arc<dyn Fn(&mut nook_core::room_chat::RoomChat) + Send + Sync> = std::sync::Arc::new(move |chat| nook_core::templates::apply_discord_setup(chat, &setup));
                                    this.start(OpenSpace { secret: new_secret(), server, fresh: true, name, setup: Some(apply), ..Default::default() }, window, cx);
                                }
                                Err(why) => {
                                    this.error = Some(why);
                                    cx.notify();
                                }
                            }
                        });
                    })
                    .detach();
                    return;
                }
                let template = nook_core::templates::template(self.make_template);
                let name = if !name.is_empty() {
                    name
                } else if template.id == "scratch" {
                    format!("{}'s space", me::display_name())
                } else {
                    template.example.to_string()
                };
                let setup: Option<std::sync::Arc<dyn Fn(&mut nook_core::room_chat::RoomChat) + Send + Sync>> =
                    (template.id != "scratch").then(|| std::sync::Arc::new(move |chat: &mut nook_core::room_chat::RoomChat| nook_core::templates::apply_template(chat, template)) as _);
                self.start(OpenSpace { secret: new_secret(), server, fresh: true, name, setup, ..Default::default() }, window, cx);
            }
            Some(Dialog::Settings) => {
                if !a.is_empty() && a != me::display_name() {
                    me::save_display_name(&a);
                    for space in registry::all() {
                        space.announce_profile();
                    }
                }
                let server = server_url(&b);
                if !server.is_empty() && server != default_server() {
                    add_server(&server, true);
                    set_default_server(&server);
                    nook_core::rt::spawn(registry::catch_up());
                }
                self.close_dialog(window, cx);
                self.say("Saved.", cx);
            }
            Some(Dialog::NewChannel { voice }) => {
                let name = clean_channel(&a);
                if name.is_empty() {
                    return;
                }
                if let Some(space) = self.space() {
                    if !space.chat.lock().can("channels") {
                        self.error = Some("You can't make channels here.".into());
                        return cx.notify();
                    }
                    space.write(|c| c.make_channel(&name, voice, &[]));
                    self.close_dialog(window, cx);
                    if !voice {
                        self.pick_channel(name, window, cx);
                    }
                }
            }
            Some(Dialog::Topic) => {
                if let Some(space) = self.space() {
                    let ch = self.channel_in(&space);
                    space.write(|c| c.set_topic(&ch, &a, false));
                }
                self.close_dialog(window, cx);
            }
            Some(Dialog::LeaveSpace) => self.leave_space(window, cx),
            Some(Dialog::DeleteAccount) => self.delete_account(window, cx),
            Some(Dialog::LinkDevice) => self.send_to_code(cx),
            Some(Dialog::SaveBackup) => self.save_backup(window, cx),
            Some(Dialog::LogOut { .. }) => crate::account::forget_here(cx),
            Some(Dialog::Poll) => self.submit_poll(&a, &b, window, cx),
            Some(Dialog::StatusWords) => {
                crate::status::save(None, Some(&a));
                self.close_dialog(window, cx);
            }
            Some(Dialog::NewNote) => {
                self.close_dialog(window, cx);
                self.make_note(&a, window, cx);
            }
            Some(Dialog::RenameNote) => {
                self.close_dialog(window, cx);
                self.rename_note(&a, cx);
            }
            Some(Dialog::DeleteNote) => {
                self.close_dialog(window, cx);
                self.delete_note(cx);
            }
            Some(Dialog::NewBoard) => {
                self.close_dialog(window, cx);
                self.make_board(&a, cx);
            }
            Some(Dialog::RenameBoard) => {
                self.close_dialog(window, cx);
                self.rename_board(&a, cx);
            }
            Some(Dialog::DeleteBoard) => {
                self.close_dialog(window, cx);
                self.delete_board(cx);
            }
            Some(Dialog::BoardWords) => {
                self.close_dialog(window, cx);
                self.write_on_board(&a, cx);
            }
            _ => self.close_dialog(window, cx),
        }
    }

    /// Opens a space off the drawing thread (its key takes a moment to stretch), then shows it.
    pub fn start(&mut self, open: OpenSpace, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = Some(if open.fresh { "Making your space…".into() } else { "Opening the space…".into() });
        self.error = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move { registry::open(open) });
        cx.spawn_in(window, async move |this, cx| {
            let space = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match space {
                    Some(space) => {
                        this.dialog = None;
                        this.go(Page::Space(space.room.id.clone()), window, cx);
                    }
                    None => {
                        this.error = Some("That code isn't right.".into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub fn scroll(&mut self, list: &'static str) -> gpui::ScrollHandle {
        self.scrolls.entry(list).or_default().clone()
    }

    pub fn leave_space(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let room = space.room.id.clone();
        let note = space.note();
        registry::drop_space(&room);
        if let Some(note) = note {
            nook_core::rt::spawn(async move { nook_core::book::forget_space(&note).await });
        }
        self.dialog = None;
        self.go(Page::Home, window, cx);
        self.say("You left the space.", cx);
    }

    /// The account came over: off to the spaces.
    pub fn adopted(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = None;
        self.waiting = None;
        self.error = None;
        if !me::name_chosen() {
            self.welcome_name.update(cx, |f, cx| f.set_text(name, cx));
            self.has_account = false;
            self.say("Your account is here. Pick a name to finish.", cx);
            return cx.notify();
        }
        if known_servers().is_empty() {
            self.has_account = false;
            self.error = Some("Your account is here, but it names no server. Paste one.".into());
            return cx.notify();
        }
        self.welcomed = true;
        nook_core::rt::spawn(registry::load());
        crate::widgets::input::focus(&self.composer, window, cx);
        self.say(format!("Welcome back, {}.", me::display_name()), cx);
        // Nobody was "last here" on a device that has only just become them.
        crate::whats_new::mark_seen();
    }

    /// Copies the account of the Electron app on this computer.
    pub fn bring_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match nook_core::import::import_from_electron() {
            Ok(_) => {
                self.offer_found = false;
                self.tour_at = None;
                if me::name_chosen() && !known_servers().is_empty() {
                    self.welcomed = true;
                    self.came_over = true;
                    self.error = None;
                    nook_core::rt::spawn(registry::load());
                    window.focus(&self.focus, cx);
                    return cx.notify();
                }
                self.adopted(me::display_name(), window, cx)
            }
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    fn finish_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.welcome_name.read(cx).text().trim().to_string();
        let server = server_url(self.welcome_server.read(cx).text());
        if name.is_empty() {
            self.error = Some("Pick a name people will see.".into());
            return cx.notify();
        }
        if known_servers().is_empty() && server.is_empty() {
            self.error = Some("Nook needs a server to meet on. Paste its address.".into());
            return cx.notify();
        }
        me::save_display_name(&name);
        if !server.is_empty() {
            add_server(&server, true);
            set_default_server(&server);
        }
        self.error = None;
        self.welcomed = true;
        crate::came_over::told();
        // Somebody new has nothing new to see: everything is new.
        crate::whats_new::mark_seen();
        nook_core::rt::spawn(registry::load());
        crate::widgets::input::focus(&self.composer, window, cx);
        cx.notify();
    }

    fn on_composer(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.on_suggest(false, event, cx) {
            return;
        }
        match event {
            InputEvent::Submit => self.send(window, cx),
            InputEvent::Escape => {
                if self.editing.is_some() {
                    self.editing = None;
                    self.composer.update(cx, |c, cx| c.clear(cx));
                } else {
                    self.reply = None;
                }
                cx.notify();
            }
            InputEvent::UpAtTop => {
                if self.composer.read(cx).text().is_empty() {
                    self.edit_last(cx);
                }
            }
            InputEvent::PastedImage => self.paste_files(cx),
            InputEvent::Changed => {
                if !self.composer.read(cx).text().trim().is_empty() && self.editing.is_none() {
                    if let Some(space) = self.space() {
                        let channel = self.channel_in(&space);
                        crate::typing::say(&space, &channel);
                    }
                }
            }
            _ => {}
        }
    }

    fn edit_last(&mut self, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let me_key = space.chat.lock().me.clone();
        let last = self.messages.iter().rev().find(|m| m.author == me_key && !m.retracted && m.poll.is_none()).cloned();
        if let Some(m) = last {
            self.start_edit(&m, cx);
        }
    }

    pub fn start_edit(&mut self, m: &Message, cx: &mut Context<Self>) {
        self.editing = Some(m.id.clone());
        self.reply = None;
        let text = m.text.clone();
        self.composer.update(cx, |c, cx| c.set_text(text, cx));
        cx.notify();
    }

    fn send(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let text = crate::emoji::with_emoji(self.composer.read(cx).text().trim_end());
        let Some(space) = self.space() else { return };
        let channel = self.channel_in(&space);
        crate::typing::sent(&space.room.id);
        if let Some(id) = self.editing.take() {
            if !text.trim().is_empty() {
                space.write(|c| c.edit(&id, &text));
            }
            self.composer.update(cx, |c, cx| c.clear(cx));
            return cx.notify();
        }
        if self.preparing > 0 {
            self.say("Your files are still being made ready. Send again in a moment.", cx);
            return;
        }
        if !self.outbox.is_empty() {
            self.to_present();
            return self.send_with_files(space, channel, text, cx);
        }
        if text.trim().is_empty() {
            return;
        }
        if text.starts_with('/') && !text.starts_with("/me ") && self.run_command(&text, &space, &channel, _window, cx) {
            return;
        }
        // What you say is the newest, and you see it go.
        self.to_present();
        if let Some(rest) = text.strip_prefix("/me ") {
            if !channel.starts_with('@') {
                space.write(|c| c.say(rest, &channel, None, false, true, &[]));
                self.composer.update(cx, |c, cx| c.clear(cx));
                return;
            }
        }
        if let Some(to) = channel.strip_prefix('@') {
            let sent = space.write(|c| c.say_direct(to, &text, &[]));
            if sent.is_none() {
                self.say("They can't get direct messages here yet.", cx);
                return;
            }
        } else {
            let may = {
                let chat = space.chat.lock();
                chat.log.may_talk(&chat.me, &channel)
            };
            if !may {
                self.say("You can't write in this channel.", cx);
                return;
            }
            let reply = self.reply.take().map(|m| m.id.clone());
            space.write(|c| c.say(&text, &channel, reply.as_deref(), false, false, &[]));
        }
        self.composer.update(cx, |c, cx| c.clear(cx));
        cx.notify();
    }

    /// The newest message in view, and it stays so as more come in, until somebody scrolls up.
    pub fn to_present(&self) {
        self.list.set_follow_mode(FollowMode::Tail);
    }

    /// Rebuilds what the list draws when the channel or its messages moved.
    pub fn refresh_messages(&mut self, space: &Space, channel: &str) {
        let (messages, generation) = {
            let chat = space.chat.lock();
            let list: Arc<Vec<Arc<Message>>> = match channel.strip_prefix('@') {
                Some(other) => Arc::new(chat.direct_with(other).into_iter().map(Arc::new).collect()),
                None => chat.log.messages_in(channel),
            };
            let generation = chat.log.generation();
            (list, generation)
        };
        let shown = Shown {
            room: space.room.id.clone(),
            channel: channel.to_string(),
            count: messages.len(),
            newest: messages.last().map(|m| m.id.clone()).unwrap_or_default(),
            generation: if channel.starts_with('@') { self.generation } else { generation },
        };
        if shown == self.shown {
            // Nothing new here, but one of them may have been asked for.
            self.take_jump();
            return;
        }
        let same_place = shown.room == self.shown.room && shown.channel == self.shown.channel;
        self.by_id = messages.iter().enumerate().map(|(i, m)| (m.id.clone(), i)).collect();
        let before = std::mem::replace(&mut self.messages, messages);
        if same_place {
            let old = self.list.item_count();
            // Rows may change in place (an edit, a reaction): redraw them all, keep the place. At
            // the newest message the list stays there by itself. Further up, the message at the top
            // stays at the top, whatever came in above it or below.
            let top = self.list.logical_scroll_top();
            let kept = (!self.list.is_following_tail()).then(|| place_after(&before, top.item_ix, &self.by_id)).flatten();
            self.list.splice(0..old, self.messages.len());
            if let Some((item_ix, same)) = kept {
                self.list.scroll_to(ListOffset { item_ix, offset_in_item: if same { top.offset_in_item } else { px(0.) } });
            }
        } else {
            self.list.reset(self.messages.len());
            self.to_present();
            self.open_spoilers.clear();
            self.select.clear();
        }
        self.shown = shown;
        self.take_jump();
        if !channel.starts_with('@') {
            space.mark_read(channel);
        } else {
            space.mark_direct_read(&channel[1..]);
        }
    }
}

/// A channel's name as the web client makes it: lower case, dashes for spaces, short.
pub fn clean_channel(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.trim().to_lowercase().chars() {
        if c.is_whitespace() || c == '-' || c == '_' {
            if !out.ends_with('-') && !out.is_empty() {
                out.push('-');
            }
        } else if c.is_alphanumeric() {
            out.push(c);
        }
    }
    out.trim_end_matches('-').chars().take(32).collect()
}

impl Focusable for NookApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for NookApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.window_active = window.is_window_active();
        self.sweep_videos(window, cx);
        self.select.new_frame();
        let t = theme(cx);
        let body = if self.viewer.is_some() {
            // The viewer covers all of it: drawing it again for each picture of a video is slow.
            div().size_full().into_any_element()
        } else if !self.welcomed {
            self.render_welcome(window, cx).into_any_element()
        } else if self.came_over {
            self.render_came_over(cx)
        } else {
            div()
                .flex()
                .size_full()
                .child(if self.settings_open() {
                    self.render_settings(window, cx)
                } else if self.space_settings_open() {
                    self.render_space_settings(window, cx)
                } else {
                    match self.page.clone() {
                        Page::Space(room) => match registry::get(&room) {
                            Some(space) => self.render_space(space, window, cx).into_any_element(),
                            None => self.render_home(window, cx).into_any_element(),
                        },
                        Page::Home => self.render_home(window, cx).into_any_element(),
                    }
                })
                .into_any_element()
        };
        let bar = self.render_title_bar(window, cx);
        div()
            .id("root")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ToggleMute, _, cx| this.toggle_mute(cx)))
            .on_action(cx.listener(|this, _: &ToggleDeafen, _, cx| this.toggle_deafen(cx)))
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.select.dragged = false))
            .on_action(cx.listener(|this, _: &CopyPicked, _, cx| this.copy_picked(cx)))
            .on_action(cx.listener(|this, _: &LeaveVoice, _, cx| this.leave_voice(cx)))
            .on_action(cx.listener(|this, _: &Search, window, cx| {
                if this.space().is_some() {
                    this.side = None;
                    this.open_side(crate::side::Side::Search, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleShare, window, cx| {
                match nook_media::voice::in_voice().and_then(|(room, _)| registry::get(&room)) {
                    Some(space) => this.toggle_share(space, window, cx),
                    None => this.say("Join a voice channel to share your screen.", cx),
                }
            }))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                let list: Vec<std::path::PathBuf> = paths.paths().to_vec();
                if this.welcomed {
                    this.add_paths(list, cx);
                } else if let (Some(file), true) = (list.first(), this.has_account) {
                    this.take_backup(file, window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                if ev.keystroke.key == "enter" && this.came_over {
                    this.came_over_done(window, cx);
                } else if ev.keystroke.key == "enter" && this.offer_found && !this.welcomed && !this.has_account {
                    this.bring_over(window, cx);
                } else if ev.keystroke.key == "escape" && this.whats_new.is_some() {
                    this.close_whats_new(cx);
                } else if ev.keystroke.key == "escape" && this.recording_clips.open {
                    this.close_clips(cx);
                } else if ev.keystroke.key == "escape" && this.board.edit.is_some() {
                    this.board.edit = None;
                    cx.notify();
                } else if ev.keystroke.key == "escape" && this.board.maker.is_some() {
                    this.close_maker(cx);
                } else if ev.keystroke.key == "escape" && this.sound_menu {
                    this.close_sound_menu(cx);
                } else if ev.keystroke.key == "escape" && this.share_menu.is_some() {
                    this.close_share_menu(window, cx);
                } else if ev.keystroke.key == "escape" && this.dialog.is_some() && this.viewer.is_none() {
                    // One with a field closes from the field.
                    this.close_dialog(window, cx);
                } else if ev.keystroke.key == "escape" && this.stage.full && this.viewer.is_none() && this.dialog.is_none() {
                    this.leave_full_stage(window);
                    cx.notify();
                } else if ev.keystroke.key == "escape" && this.space_settings_open() && this.dialog.is_none() {
                    this.close_space_settings(window, cx);
                } else if ev.keystroke.key == "escape" && this.settings_open() && this.dialog.is_none() {
                    this.close_settings(window, cx);
                }
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.surface_0)
            .text_color(t.text_primary)
            .font_family(SANS)
            .text_size(px(15.))
            .line_height(px(22.))
            .child(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(body)
            .children(self.dialog.clone().map(|d| self.render_dialog(d, window, cx)))
            .children(self.render_full_stage(window, cx))
            .children(self.render_share_menu(window, cx))
            .children(self.render_sound_maker(window, cx))
            .children(self.render_status_menu(window, cx))
            .children(self.render_board_edit(window, cx))
            .children(self.render_viewer(window, cx))
            .children(self.busy.clone().map(|b| {
                div()
                    .absolute()
                    .inset_0()
                    .bg(t.scrim)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().px(px(20.)).py(px(14.)).rounded(px(14.)).bg(t.surface_1).font_weight(FontWeight::SEMIBOLD).child(b))
            }))
            .children((self.notify_offer && self.welcomed && !self.came_over && self.whats_new.is_none() && self.dialog.is_none() && self.viewer.is_none() && !self.settings_open()).then(|| self.render_notify_offer(cx)))
            .children(self.render_clips(window, cx))
            .children(self.render_call_card(cx))
            .children(self.render_whats_new(window, cx))
            .children(self.render_select_menu(cx))
            .children(self.toast.clone().map(|(text, _)| {
                div().absolute().bottom(px(24.)).left_0().right_0().flex().justify_center().child(
                    div().px(px(16.)).py(px(10.)).rounded(px(12.)).bg(t.brand).text_color(t.on_brand).text_size(px(14.)).shadow_lg().child(SharedString::from(text)),
                )
            }))
            .map(|d| {
                #[cfg(target_os = "linux")]
                let d = d.children(crate::views::window_edges(window));
                d
            }),
            )
    }
}

/// Where the message at `top` is in the list as it is now, by its id, and whether it is still
/// there: else the first one after it that is.
fn place_after(before: &[Arc<Message>], top: usize, now: &HashMap<String, usize>) -> Option<(usize, bool)> {
    before.iter().enumerate().skip(top).find_map(|(i, m)| now.get(&m.id).map(|at| (*at, i == top)))
}
