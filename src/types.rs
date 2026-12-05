//! Everything the JSON API sends or accepts. `cargo test` exports these to
//! `web/src/lib/api/types/` (ts-rs), so the Svelte app never hand-copies a shape.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[ts(export)]
pub struct Address {
    pub name: Option<String>,
    pub email: String,
}

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Special {
    Inbox,
    Sent,
    Drafts,
    Trash,
    Junk,
    Archive,
}

#[derive(Serialize, TS, Clone, Debug)]
#[ts(export)]
pub struct Folder {
    /// The IMAP name, exactly as the server spells it (modified UTF-7). Send this back.
    pub path: String,
    /// Human-readable leaf name.
    pub name: String,
    pub delimiter: Option<String>,
    pub special: Option<Special>,
    pub selectable: bool,
    /// Shown in the folder list (IMAP subscription). Inbox and special folders always are.
    pub subscribed: bool,
    pub total: u32,
    pub unread: u32,
}

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, Default, PartialEq)]
#[ts(export)]
pub struct Flags {
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub forwarded: bool,
    pub draft: bool,
    /// A read receipt was sent or declined (`$MDNSent`, RFC 3503): never ask again.
    #[serde(default)]
    pub mdn_sent: bool,
    /// How the user answered the calendar invitation in this message, if they did.
    #[serde(default)]
    pub invite_reply: Option<InviteReply>,
    /// Labels as bits: bit n-1 set = label n ($label1…$label5, as Thunderbird uses them).
    #[serde(default)]
    pub labels: u8,
    /// The user unsubscribed from this message's list here (`$Unsubscribed`).
    #[serde(default)]
    pub unsubscribed: bool,
}

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum InviteReply {
    Accepted,
    Tentative,
    Declined,
}

/// A calendar invitation (iMIP, RFC 6047) found in a message.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[ts(export)]
pub struct Invite {
    /// REQUEST (an invitation), CANCEL, REPLY, PUBLISH…
    pub method: String,
    pub summary: String,
    pub location: Option<String>,
    pub description: Option<String>,
    /// RFC 3339 with offset when the time is absolute (UTC); "YYYY-MM-DDTHH:MM:SS" in `tz`
    /// otherwise; "YYYY-MM-DD" for all-day events.
    pub start: Option<String>,
    pub end: Option<String>,
    pub all_day: bool,
    /// The TZID the times are in, when they are neither UTC nor floating.
    pub tz: Option<String>,
    pub organizer: Option<Address>,
    pub attendees: Vec<Attendee>,
    /// The event was cancelled (METHOD:CANCEL or STATUS:CANCELLED).
    pub cancelled: bool,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[ts(export)]
pub struct Attendee {
    pub name: Option<String>,
    pub email: String,
    /// NEEDS-ACTION, ACCEPTED, TENTATIVE, DECLINED…
    pub status: String,
}

#[derive(Serialize, TS, Clone, Debug)]
#[ts(export)]
pub struct MessageSummary {
    pub uid: u32,
    pub subject: String,
    pub from: Option<Address>,
    pub to: Vec<Address>,
    /// RFC 3339.
    pub date: Option<String>,
    pub size: u32,
    pub flags: Flags,
    pub has_attachments: bool,
    /// Messages with the same key belong to one conversation (root of References).
    pub thread_key: String,
    pub message_id: Option<String>,
    /// How many ancestors the message names (References, else In-Reply-To): a reply is
    /// always deeper than what it answers, which orders a thread when dates tie.
    pub depth: u32,
    /// 1 (highest) … 5 (lowest); 3 is normal (X-Priority, or Importance / Priority).
    pub priority: u8,
}

#[derive(Serialize, TS, Debug)]
#[ts(export)]
pub struct MessagePage {
    pub folder: String,
    pub total: u32,
    pub page: u32,
    pub page_size: u32,
    pub messages: Vec<MessageSummary>,
}

#[derive(Serialize, TS, Clone, Debug)]
#[ts(export)]
pub struct Attachment {
    pub index: u32,
    pub filename: String,
    pub content_type: String,
    pub size: u32,
}

#[derive(Serialize, TS, Debug, Clone)]
#[ts(export)]
pub struct MessageDetail {
    pub folder: String,
    pub uid: u32,
    pub subject: String,
    pub from: Option<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    /// Only present on your own stored copies (Sent, Drafts).
    pub bcc: Vec<Address>,
    pub reply_to: Vec<Address>,
    pub date: Option<String>,
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub flags: Flags,
    /// A complete, sanitized HTML document for a sandboxed `<iframe srcdoc>`. Never insert
    /// it into the app's own DOM.
    pub html: Option<String>,
    pub text: Option<String>,
    /// True when remote images were stripped; re-request with `images=1` to allow them.
    pub remote_images_blocked: bool,
    pub attachments: Vec<Attachment>,
    /// Where the sender wants a read receipt sent (Disposition-Notification-To), if anywhere.
    pub receipt_to: Option<String>,
    pub invite: Option<Invite>,
    /// 1 (highest) … 5 (lowest); 3 is normal.
    pub priority: u8,
    /// How to leave the mailing list this came from (List-Unsubscribe), if it says.
    pub unsubscribe: Option<Unsubscribe>,
    /// The list's posting address (List-Post), for "Reply to list".
    pub list_post: Option<String>,
    /// People in attached contact cards (.vcf), for "Import contact".
    pub cards: Vec<CardPreview>,
    /// The sender is in the address book (not cached: contacts change).
    #[serde(default)]
    pub sender_is_contact: bool,
    /// That contact's id when it has a photo (GET /api/contacts/{id}/photo).
    #[serde(default)]
    #[ts(type = "number | null")]
    pub sender_photo: Option<i64>,
}

/// RFC 2369 / RFC 8058 unsubscribe methods a list message offers.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[ts(export)]
pub struct Unsubscribe {
    /// The https URL accepts a one-click POST (List-Unsubscribe-Post): we can do it for you.
    pub one_click: bool,
    pub url: Option<String>,
    pub mailto: Option<String>,
}

/// Mailbox storage from the server's QUOTA extension (RFC 2087/9208), in bytes.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[ts(export)]
pub struct Quota {
    #[ts(type = "number")]
    pub used: u64,
    /// `None` when the server reports usage but no limit.
    #[ts(type = "number | null")]
    pub limit: Option<u64>,
}

#[derive(Serialize, TS, Debug)]
#[ts(export)]
pub struct SessionInfo {
    pub email: String,
    pub csrf: String,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug)]
#[ts(export)]
pub struct MessageRef {
    pub folder: String,
    pub uid: u32,
}

#[derive(Deserialize, TS, Clone, Copy, Debug)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum FlagName {
    Seen,
    Flagged,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct FlagRequest {
    pub folder: String,
    pub uids: Vec<u32>,
    pub flag: FlagName,
    pub value: bool,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct MoveRequest {
    pub folder: String,
    pub uids: Vec<u32>,
    pub to: String,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct UidsRequest {
    pub folder: String,
    pub uids: Vec<u32>,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct FolderRequest {
    pub folder: String,
}

#[derive(Serialize, TS, Debug)]
#[ts(export)]
pub struct Upload {
    pub id: String,
    pub filename: String,
    pub content_type: String,
    pub size: u32,
}

/// Attachments to carry over from an existing message (forwarding, or reopening a draft).
#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct KeepAttachments {
    pub source: MessageRef,
    pub indices: Vec<u32>,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct ComposeRequest {
    /// Comma-separated, `Name <addr>` or bare addresses.
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub text: String,
    pub uploads: Vec<String>,
    pub keep: Option<KeepAttachments>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// Gets \Answered once sent.
    pub reply_of: Option<MessageRef>,
    /// Gets $Forwarded once sent.
    pub forward_of: Option<MessageRef>,
    /// The draft this compose was saved as; replaced on save, removed on send.
    pub draft: Option<MessageRef>,
    /// Rich-text body. When present, `text` is its plain-text alternative.
    #[serde(default)]
    pub html: Option<String>,
    /// Uploads the HTML references as `cid:<upload id>` (pasted / dropped images).
    #[serde(default)]
    pub inline_uploads: Vec<String>,
    /// Sender name / Reply-To come from this identity; `None` uses the default.
    #[serde(default)]
    #[ts(type = "number | null")]
    pub identity: Option<i64>,
    /// Ask for a read receipt (Disposition-Notification-To: the sender).
    #[serde(default)]
    pub receipt: bool,
    /// Send later: RFC 3339. Absent sends now.
    #[serde(default)]
    pub send_at: Option<String>,
    /// 1 high, 3 normal (no header), 5 low.
    #[serde(default)]
    pub priority: Option<u8>,
    /// Messages attached whole, as .eml (forward as attachment).
    #[serde(default)]
    pub attach_messages: Vec<MessageRef>,
    /// Where the sent copy goes: absent = the Sent folder, "" = don't keep one, else a folder.
    #[serde(default)]
    pub save_to: Option<String>,
}

#[derive(Serialize, TS, Debug)]
#[ts(export)]
pub struct DraftSaved {
    pub draft: Option<MessageRef>,
}

#[derive(Serialize, TS, Clone, Debug)]
#[ts(export)]
pub struct LiveEvent {
    /// The folder whose contents changed.
    pub folder: String,
}

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// When remote images in HTML mail load without asking.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum RemoteImages {
    #[default]
    Never,
    /// Only for senders in the address book.
    Contacts,
    Always,
}

/// What the message list is ordered by (IMAP SORT, RFC 5256).
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum SortKey {
    /// When the message reached the mailbox.
    #[default]
    Arrival,
    /// The Date header (when it was sent).
    Date,
    From,
    /// For Sent and Drafts, where the sender is always you.
    To,
    Subject,
    Size,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(default)]
#[ts(export)]
pub struct Prefs {
    pub page_size: u32,
    pub conversations: bool,
    /// Start new messages in the rich-text editor.
    pub compose_html: bool,
    pub theme: Theme,
    pub remote_images: RemoteImages,
    pub sort: SortKey,
    /// Newest / largest / Z first.
    pub sort_desc: bool,
    /// Show a desktop notification when new mail arrives in Inbox (this browser must allow it).
    pub notify_desktop: bool,
    /// Play a short sound when new mail arrives in Inbox.
    pub notify_sound: bool,
    /// Seconds a sent message waits so it can be undone (0 sends at once).
    pub undo_send_seconds: u32,
    /// Names of labels 1…5.
    pub labels: Vec<String>,
    /// Sign out after this many minutes without activity (0: only after 12 idle hours).
    pub auto_logout_minutes: u32,
    /// Mark an opened message read after this many seconds (0: at once, -1: never).
    pub mark_read_seconds: i32,
    /// Underline misspelled words while writing (the browser's own checker).
    pub spellcheck: bool,
    /// Language new messages are written in, for the spell checker ("" = the browser's).
    pub compose_lang: String,
    /// What to do when a message asks for a read receipt.
    pub receipts: ReceiptPolicy,
    /// Keep a reply's sent copy in the folder of the message it answers (Roundcube's
    /// "Place replies in the folder of the message being replied to").
    pub reply_in_folder: bool,
}

/// Roundcube's "On request for return receipt" choices.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReceiptPolicy {
    #[default]
    Ask,
    /// Send to anyone.
    Always,
    /// Send to my contacts, ask for everyone else.
    ContactsElseAsk,
    /// Send to my contacts, ignore everyone else.
    ContactsElseIgnore,
    /// Never send, don't ask.
    Ignore,
}

pub const DEFAULT_LABELS: [&str; 5] = ["Important", "Work", "Personal", "To do", "Later"];

impl Default for Prefs {
    fn default() -> Self {
        Self {
            page_size: 50,
            conversations: true,
            compose_html: false,
            theme: Theme::System,
            remote_images: RemoteImages::Never,
            sort: SortKey::Arrival,
            sort_desc: true,
            notify_desktop: false,
            notify_sound: false,
            undo_send_seconds: 5,
            labels: DEFAULT_LABELS.iter().map(|s| (*s).to_owned()).collect(),
            auto_logout_minutes: 0,
            mark_read_seconds: 0,
            spellcheck: true,
            compose_lang: String::new(),
            receipts: ReceiptPolicy::Ask,
            reply_in_folder: false,
        }
    }
}

#[derive(Serialize, TS, Clone, Debug)]
#[ts(export)]
pub struct Identity {
    /// Absent for the built-in identity of an account that has not saved any.
    #[ts(type = "number | null")]
    pub id: Option<i64>,
    /// Always the login address.
    pub email: String,
    pub name: String,
    pub reply_to: String,
    pub signature: String,
    /// Formatted signature (sanitized HTML) for rich-text messages; empty = the plain one.
    pub signature_html: String,
    pub is_default: bool,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct IdentityInput {
    #[ts(type = "number | null")]
    pub id: Option<i64>,
    pub name: String,
    pub reply_to: String,
    pub signature: String,
    #[serde(default)]
    pub signature_html: String,
    pub is_default: bool,
}

/// A whole message to start from.
#[derive(Serialize, TS, Clone, Debug)]
#[ts(export)]
pub struct Template {
    #[ts(type = "number")]
    pub id: i64,
    pub name: String,
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub text: String,
    /// Rich-text body, when it was written in rich text.
    pub html: Option<String>,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct TemplateInput {
    #[ts(type = "number | null")]
    pub id: Option<i64>,
    pub name: String,
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
}

#[derive(Serialize, TS, Debug)]
#[ts(export)]
pub struct FolderSize {
    pub path: String,
    pub name: String,
    pub messages: u32,
    #[ts(type = "number")]
    pub bytes: u64,
}

/// Where the space goes: each folder, and the largest messages anywhere.
#[derive(Serialize, TS, Debug)]
#[ts(export)]
pub struct Storage {
    pub quota: Option<Quota>,
    pub folders: Vec<FolderSize>,
    pub largest: Vec<SearchHit>,
}

#[derive(Serialize, TS, Clone, Debug)]
#[ts(export)]
pub struct Contact {
    #[ts(type = "number")]
    pub id: i64,
    pub name: String,
    pub email: String,
    /// False for addresses only collected from sent mail.
    pub saved: bool,
    /// Addresses besides `email`.
    pub emails: Vec<String>,
    pub phones: Vec<Phone>,
    pub nickname: String,
    pub organization: String,
    pub department: String,
    /// Job title.
    pub title: String,
    /// Postal address, free text (may span lines).
    pub address: String,
    pub website: String,
    /// YYYY-MM-DD.
    pub birthday: Option<String>,
    pub notes: String,
    /// GET /api/contacts/{id}/photo serves it.
    pub has_photo: bool,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq, Default)]
#[ts(export)]
pub struct Phone {
    /// "mobile", "work", "home", "other" or "" (unspecified).
    pub kind: String,
    pub number: String,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct ContactInput {
    #[ts(type = "number | null")]
    pub id: Option<i64>,
    pub name: String,
    pub email: String,
    #[serde(default)]
    pub emails: Vec<String>,
    #[serde(default)]
    pub phones: Vec<Phone>,
    #[serde(default)]
    pub nickname: String,
    #[serde(default)]
    pub organization: String,
    #[serde(default)]
    pub department: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub website: String,
    #[serde(default)]
    pub birthday: Option<String>,
    #[serde(default)]
    pub notes: String,
}

#[derive(Serialize, TS, Clone, Debug)]
#[ts(export)]
pub struct ContactGroup {
    #[ts(type = "number")]
    pub id: i64,
    pub name: String,
    /// Ids of the saved contacts in the group.
    #[ts(type = "number[]")]
    pub members: Vec<i64>,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct ContactGroupInput {
    #[ts(type = "number | null")]
    pub id: Option<i64>,
    pub name: String,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct GroupMembersRequest {
    #[ts(type = "number[]")]
    pub contacts: Vec<i64>,
    /// True adds them to the group, false removes them.
    pub add: bool,
}

/// An autocomplete suggestion while typing a recipient: one contact, or a group that
/// expands into its members' addresses.
#[derive(Serialize, TS, Clone, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
#[ts(export)]
pub enum Suggestion {
    Contact {
        #[ts(type = "number")]
        id: i64,
        name: String,
        email: String,
    },
    Group {
        #[ts(type = "number")]
        id: i64,
        name: String,
        members: Vec<Address>,
    },
}

/// Which messages a filter applies to.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum FilterMatch {
    /// Every rule matches.
    All,
    /// At least one rule matches.
    Any,
    /// Every incoming message (no rules).
    Always,
}

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum RuleField {
    Subject,
    From,
    To,
    Cc,
    /// To or Cc.
    Recipient,
    Body,
    /// Message size; the value is a number with an optional K, M or G.
    Size,
    /// The conversation: References or In-Reply-To mention this Message-ID.
    Thread,
}

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RuleOp {
    Contains,
    NotContains,
    Is,
    NotIs,
    /// Size only.
    Over,
    /// Size only.
    Under,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[ts(export)]
pub struct FilterRule {
    pub field: RuleField,
    pub op: RuleOp,
    pub value: String,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum FilterAction {
    /// Move to a folder (its IMAP path, as `Folder::path`).
    Move {
        folder: String,
    },
    /// File a copy in a folder and keep the message in Inbox too.
    Copy {
        folder: String,
    },
    /// Redirect to another address; no copy is kept.
    Forward {
        to: String,
    },
    /// Send a copy to another address and keep the message.
    ForwardCopy {
        to: String,
    },
    /// Delete it on arrival.
    Discard,
    MarkRead,
    Star,
    /// Don't run the filters after this one.
    Stop,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[ts(export)]
pub struct Filter {
    pub name: String,
    pub enabled: bool,
    #[serde(rename = "match")]
    #[ts(rename = "match")]
    pub matching: FilterMatch,
    pub rules: Vec<FilterRule>,
    pub actions: Vec<FilterAction>,
    /// Set when the filter uses Sieve this editor can't show (written by another client):
    /// its exact script text, kept as is. `matching`, `rules` and `actions` are then empty.
    pub raw: Option<String>,
}

/// The automatic reply ("out of office").
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq, Default)]
#[ts(export)]
pub struct Vacation {
    pub enabled: bool,
    pub subject: String,
    pub body: String,
    /// First and last day it replies (YYYY-MM-DD), both optional.
    pub start: Option<String>,
    pub end: Option<String>,
    /// The time zone `start`/`end` are in, as "+0800". The browser sends its own.
    pub zone: Option<String>,
    /// Reply to the same sender at most once in this many days (server default if unset).
    pub days: Option<u32>,
    /// Kept from scripts other clients wrote: the addresses counted as yours.
    pub addresses: Vec<String>,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq, Default)]
#[ts(export)]
pub struct Filters {
    pub filters: Vec<Filter>,
    pub vacation: Vacation,
}

#[derive(Serialize, TS, Debug)]
#[ts(export)]
pub struct PublicConfig {
    pub app_name: String,
    pub version: String,
    pub license: String,
    /// Where to get the source of the version running here (AGPL-3.0 §13).
    pub source_url: String,
    /// Mail filters and the automatic reply are available (ManageSieve is configured).
    pub filters: bool,
    /// Send later and snooze are available (SCHEDULE_KEY is set).
    pub scheduling: bool,
    /// Users can change their password here (PASSWORD_API_URL is set).
    pub password_change: bool,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct RedirectRequest {
    pub folder: String,
    pub uid: u32,
    /// Comma-separated addresses.
    pub to: String,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct LabelRequest {
    pub folder: String,
    pub uids: Vec<u32>,
    /// 1…5.
    pub label: u8,
    pub value: bool,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct SubscribeRequest {
    pub folder: String,
    pub subscribed: bool,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct PasswordRequest {
    pub current: String,
    pub new: String,
}

#[derive(Serialize, TS, Debug)]
#[ts(export)]
pub struct ImportResult {
    pub imported: u32,
    /// Entries that weren't messages / contacts.
    pub skipped: u32,
}

#[derive(Serialize, TS, Debug)]
#[ts(export)]
pub struct UnsubscribeResult {
    /// "done" (one-click or mail sent for you) or "open" (finish on the list's web page).
    pub outcome: String,
    pub url: Option<String>,
}

/// A saved reply ("canned response") to insert while writing.
#[derive(Serialize, TS, Clone, Debug)]
#[ts(export)]
pub struct Response {
    #[ts(type = "number")]
    pub id: i64,
    pub name: String,
    pub text: String,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct ResponseInput {
    #[ts(type = "number | null")]
    pub id: Option<i64>,
    pub name: String,
    pub text: String,
}

/// Someone in a vCard attachment.
#[derive(Serialize, TS, Debug, Clone)]
#[ts(export)]
pub struct CardPreview {
    /// The attachment it is in.
    pub index: u32,
    pub name: String,
    pub email: String,
}

/// One attachment of one message.
#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct AttachmentRef {
    pub folder: String,
    pub uid: u32,
    pub index: u32,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct ReceiptRequest {
    pub folder: String,
    pub uid: u32,
    /// True sends the receipt; false declines (it is never asked again either way).
    pub send: bool,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct InviteReplyRequest {
    pub folder: String,
    pub uid: u32,
    pub reply: InviteReply,
}

/// A message waiting to be sent later.
#[derive(Serialize, TS, Clone, Debug)]
#[ts(export)]
pub struct Scheduled {
    #[ts(type = "number")]
    pub id: i64,
    /// RFC 3339.
    pub send_at: String,
    pub subject: String,
    pub to: Vec<Address>,
    /// Set when sending failed for good; the message stays here until the user acts.
    pub error: Option<String>,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct SnoozeRequest {
    pub folder: String,
    pub uids: Vec<u32>,
    /// RFC 3339.
    pub until: String,
}

/// A snoozed message, as it sits in the Snoozed folder.
#[derive(Serialize, TS, Clone, Debug)]
#[ts(export)]
pub struct Snoozed {
    pub folder: String,
    pub uid: u32,
    /// RFC 3339.
    pub until: String,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct CreateFolderRequest {
    /// Wire path of the parent, or `None` for top level.
    pub parent: Option<String>,
    /// Display name; the server encodes it.
    pub name: String,
}

#[derive(Deserialize, TS, Debug)]
#[ts(export)]
pub struct RenameFolderRequest {
    pub folder: String,
    /// New display name for the last path segment.
    pub name: String,
}

/// Where messages went, so the UI can offer Undo (a move back from `to`).
#[derive(Serialize, TS, Debug)]
#[ts(export)]
pub struct MoveResult {
    /// Destination folder; `None` when the messages were deleted permanently.
    pub to: Option<String>,
    /// Their UIDs in `to`.
    pub uids: Vec<u32>,
}

#[derive(Serialize, TS, Debug)]
#[ts(export)]
pub struct SearchHit {
    /// Wire path of the folder the message is in.
    pub folder: String,
    pub message: MessageSummary,
}

#[derive(Serialize, TS, Debug)]
#[ts(export)]
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    /// True when more messages matched than are returned.
    pub truncated: bool,
}

/// A conversation: every message sharing the opened one's thread, across its folder,
/// Inbox and Sent, oldest first, one entry per Message-ID.
#[derive(Serialize, TS, Debug)]
#[ts(export)]
pub struct Thread {
    pub items: Vec<SearchHit>,
}
