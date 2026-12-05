# Roadmap

The core client is complete and covered by end-to-end tests. Roughly in order of value,
this is what a general-purpose webmail client still needs. Contributions welcome — open an
issue first for anything large.

## Next

- **Translations.** The UI is English-only. Extract strings and add a locale switch
  (browser default, overridable in Settings).
- Show calendar invitations (`text/calendar`) readably.
- Several accounts in one webmail; sign-in with Google / Microsoft (OAuth2); PGP.
- Push notifications on phones with the app closed.
- Folder subscriptions; vCard import/export.

## Later

- Import/export: contacts as vCard, messages as `.eml` / mbox.
- Previews for PDFs and other common attachment types.
- Faster first-time search on very large mailboxes. Uncached body search costs ~400 ms on
  20,000 messages because the server scans bodies; enabling a full-text index on the
  server (e.g. Dovecot FTS with flatcurve) fixes it without changes here.
- Download all attachments as a zip; forward as attachment.
- Aliases as identities, once the server can say which addresses an account may send as.

## Done

- Core mail: folders, threaded list, reader, compose, attachments, drafts, search,
  flags, move/junk/delete, live updates.
- Identities and signatures, address book with autocomplete, preferences (theme, page
  size, conversations, remote images).
- Folder management, view source / `.eml` / print, image previews, all-folder search,
  conversation view, rich-text compose with inline images.
- Undo for delete/move, resilience to mail-server outages, session-expiry recovery,
  large-mailbox performance, accessibility (WCAG 2.1 AA).
- Filters and out-of-office over ManageSieve (Roundcube-compatible scripts), sort orders,
  Archive and Not junk (`$Junk`/`$NotJunk` keywords for spam training), quota, new-mail
  desktop notifications and sound, contact groups.
- Saved replies, read receipts (ask and answer), calendar invitations (show, answer,
  add to calendar), folded quotes, download all attachments, send later, snooze.
- Undo send, unsubscribe, filter from a message, forward as attachment, redirect, priority,
  PDF preview, search operators and form, labels, folder visibility, import / export
  (mail and vCard), change password, auto sign-out.
- Roundcube parity: editor formatting (fonts, sizes, colours, alignment, tables), reply to
  list, import an attached vCard, fuller contacts (more addresses and phones, address,
  website, birthday, photo, CSV import with groups), automatic read receipts, choose where
  the sent copy goes, spam filter training through Junk moves (server side).
- Phones: swipe to archive / mark read, pull to refresh, installable app polish (install
  button, shortcuts, icon badge, safe areas). Mark-as-read delay, spell-check language,
  contact phone / organization / title / notes.
- Block sender, attachment reminder, mute conversation, shortcut help, storage page,
  print conversation, templates, formatted signatures.
