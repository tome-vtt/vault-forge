# Vault Forge

A desktop app that turns a user's own 5eTools or Pf2eTools data into linked Obsidian notes by
running ttrpg-convert-cli for them.

## Language

**Profile**:
One vault plus the books and settings that go into it, saved as a converter config file, with the settings the converter does not read (its name, game rules, game data address, vault and book images switch) kept beside it.
_Avoid_: project, campaign, config

**App settings**:
Choices that belong to the app as a whole rather than to any one profile, such as its appearance.
_Avoid_: preferences, options, config

**Appearance**:
How the app looks: System, which follows the operating system's light or dark look as it changes, or Light, or Dark. System by default.
_Avoid_: theme (for the user's choice), skin, mode

**Game data**:
The 5eTools or Pf2eTools data a profile reads its books from, downloaded from an address the user pastes: a link to a zip file, or a GitHub repository page, which the profile saves as that repository's zip download.
_Avoid_: source data, data folder, dataset

**Data cache**:
The app's store of downloaded game data, one copy per download address, shared by every profile using it.
_Avoid_: download folder, data store

**Book images**:
The optional second download a profile can switch on, holding the books' portraits and maps, from a second address the user pastes. Off by default.
_Avoid_: assets, media, img

**Book**:
One source in the game data (a rulebook, supplement or adventure), named by its source code such as XPHB. Adventures are Books, but the converter keeps their codes apart from the others', so the screens name them apart too, as "books and adventures".
_Avoid_: source, module

**Homebrew**:
Extra game data files the user picks for a profile, converted alongside its books. A file's own books and adventures are listed among the profile's Books, tagged Homebrew; a file is converted when one of its titles is ticked, or when it has none to tick.
_Avoid_: custom content, extras

**Template**:
The layout the converter writes one type of note with, such as monsters or spells. Built in, or from a folder of the user's own that replaces them type by type.
_Avoid_: layout file, theme

**Vault**:
The user's Obsidian folder that converted notes go into.
_Avoid_: output folder, destination

**Conversion**:
One run of the converter for a profile, from pressing Convert to the vault being updated or left as it was.
_Avoid_: run, export, job

**Last run**:
The record of a profile's most recent conversion: its counts, warnings and log.
_Avoid_: history, result

**Holding folder**:
Where a conversion writes its notes before they replace the vault's converted notes.
_Avoid_: staging, temp folder

**Converter**:
The bundled ttrpg-convert-cli program.
_Avoid_: CLI, tool

**Engine**:
The part of Vault Forge with no screens, which holds every rule and is the only thing the screens ask.
_Avoid_: backend, core, service

**Release check**:
The Engine's launch-time look at GitHub for a newer Vault Forge; when one is out, the top bar shows a notice with a link to its release page. It never installs anything.
_Avoid_: update check, auto-update
