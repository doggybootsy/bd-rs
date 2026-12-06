# Class names once the symbols are gone

Phoenix builds after 2233 ship without their export trie, so there are no Rust
names to derive classes from. Today `bd symbols` names a stripped build by
matching its code against an older build that still has names. Each idea below
was tested on three real builds:

- 2208 and 2233, which have names, used as ground truth;
- 2498, which is stripped.

Each section gives the numbers and examples behind a proposal.

Terms used below:

- An **id** is the string Discord passes to GPUI's `.id("dm-item")`. It is in
  the binary as data and becomes `#dm-item` in CSS.
- A **class** is a name BD derives from the Rust type that renders the element,
  so `DmRowView` becomes `.dm-row-view`. On stripped builds BD has to work out
  the type name itself.

The method: an indexer records, for every function, the literal strings it loads
(`adrp`/`add` plus a `movz` length, the way Rust passes `&'static str`), its
calls, and the function pointers it loads (code and vtables).

## Summary

The verdicts below are from the first round. The **Decision** section at the end
replaces ideas 2 and 3: classes from inferred names need a per-build list, and
were dropped in favour of names the running app provides.

| Idea | Verdict | Key number |
|---|---|---|
| 1. Element ids as the main theme API | **Adopt** | 96.5% of ids kept 2208→2233, 77% across the 2233→2498 jump |
| 2. Name functions by the strings they use | **Adopt** (next to code matching) | 1,114 / 1,859 render fns named 2208→2233 with **1** error; **+632 new names** on 2498 |
| 3. String fingerprints as a check on code matching | **Adopt** | finds probably wrong names in today's 2498 symbols (examples below) |
| 4. Classes for crate and module path segments | **Drop from the theme API** | 255 types changed crate 2233→2498 |
| 5. Type-name strings → views | Good for vocabulary, weak for mapping | 97% of views keep their type string; finding `render` from it: 120 right, 14 wrong |
| 6. Translation keys as attributes | Fallback only | 64.6% kept 2233→2498, less stable than ids |
| 7. Source file paths | Dead end | 5–7 `.rs` strings per build |
| 8. Check selectors at patch time | **Adopt** | the 2498 hide rule fails for 3 different reasons, each detectable offline |

## 1. Element ids are the stable vocabulary

Ids (`div().id("dm-wrap")`) are string data. Stripping can't remove them, and
Discord's own developers write them.

| | ids | kept in next build |
|---|---|---|
| 2208 | 14,747 | 96.5% (→2233) |
| 2233 | 14,622 | 77.1% (→2498, a much larger jump) |
| 2498 | 12,485 | |

Examples from the DM list on 2498:

- `dm-item`, `dm-wrap`, `dm-top-item`, `dm-list-box`;
- `dm-name`, `dm-avatar-hover`, `dm-status`.

Removed in 2498:

- `dm-quests`, `dm-quests-hero-art-image`;
- `dm-nitro-tab-tooltip`, `dm-welcome-body`.

Added in 2498:

- `dm-shop-row`, `dm-nitro-row-ix`;
- `dm-profile-aside`, `dm-header-avatar`.

**Proposal:** document `#id` as the main way to target UI in themes. Ship a
per-build list of ids, so a theme author can diff two builds.

## 2. Name functions by the strings they use

A function's string set (ids, translation keys, type names, UI text) usually
survives a recompile even when its machine code changes. Matching:

- Strings used by more than 20 functions are ignored.
- An exact match of the set wins.
- Otherwise the best Jaccard match is taken, if it is ≥ 0.6 and leads the
  runner-up by ≥ 0.15.

**Ground truth (2208 → 2233, both named):**

| result | render fns |
|---|---|
| exact match, same name | 667 |
| fuzzy match, same name | 447 |
| **wrong name** | **1** (a helper with the same strings as an inlined render) |
| no strings of its own | 538 |
| no match / not unique | 202 |

That is 60% coverage at 99.9% precision.

**Stripped build (2233 → 2498):**

- 246 agree with the code-matched names in `phoenix-symbols/2498.symbols`;
- **632 render functions with no name today get one**, against 429 named today;
- 5 disagree (see 3).

Example new names, with the strings that identify them:

| 2498 function gets | because it loads |
|---|---|
| `conjure::preview::PopoutView` | `conjure-preview-fullscreen`, `conjure-preview-exit-fullscreen`, "Exit Full Screen" |
| `reaction::RollingCount` | `{}-odometer-{}-{}`, `…reaction::Odometer` |
| `favorites::AddCategoryModal` | "Category Name", "Create Category" |
| `image_crop::ImageCropModal` | "Image editor, {filename}", "Apply", … |

**Proposal:** `bd symbols` runs both matchers and keeps a name when either is
certain and they don't contradict each other. Functions with no strings of their
own (538) stay with code matching.

## 3. Fingerprints catch wrong names

Where the two matchers disagree on 2498, the string evidence is usually
convincing and the code-matched name isn't:

| 2498 function | code match says | its strings say |
|---|---|---|
| loads `test-mode-notice`, `test-mode-notice-text` | `EntranceGuildIcon::render` | `ApplicationTestModeNotice` |
| loads `nitro-xbox-highlight-banner`, `-logo`, `-subscribe` | `ReactionTooltip::render` | `XboxPartnerPassBentoBox` |
| loads `clip-grid-return`, "Back to single mode" | `MediaViewerThumb::render` | `ClipEmbedHeader` |

A wrong name is worse than none: `.reaction-tooltip` would style an Xbox promo.
**Proposal:** when the matchers disagree, drop the name (no class) and list it
in `bd symbols` output.

## 4. Crate and module path classes break on refactors

Today each type also gets one class per module segment
(`.discord-desktop`, `.sidebar`, …). Discord is splitting `discord_desktop`
into smaller crates:

| | types at the same path | types that moved |
|---|---|---|
| 2208 → 2233 | 2,917 | 18 |
| 2233 → 2498 | 2,409 | **255** |

Examples:

- `discord_desktop::ui::sidebar::dm_row_view::DmRowView` became
  `discord_desktop_private_channels::ui::sidebar::dm_row_view::DmRowView`. A
  theme using `.dm-row-view.discord-desktop` broke, while `.dm-row-view` kept
  working.
- `discord_desktop::nav::notifications_inbox::TitleBarBadges` became
  `discord_desktop_workspace::ui::title_bar::TitleBarBadges`.

**Proposal:** promise short classes only (`.dm-row-view`). Keep the full path in
`[view=…]` / `[component=…]` for debugging, but document it as unstable.

Short-class collisions are rare and mostly not themable:

- 50 short names are shared by 2+ of 1,867 render types;
- the biggest groups are generic wrappers (`Part` ×62, `Inert` ×9) and devtools
  `Panel` ×60;
- real collisions like `DragPreview` ×4 need the attribute form.

## 5. Type-name strings → views

GPUI keeps `type_name` strings for entities, so views can't lose them: 845 of
870 views (97%) in 2233 load their type string, and 2498 has about 2,800
distinct `discord_desktop…`/`mana_…` type paths. That's enough to tell which
view classes **exist** on a build (for idea 8).

Finding a view's `render` from its type string by call graph (the string's
loaders → `any_view::render::<T>` → `T::render`, picking the function only that
type reaches) was weak on ground truth: 120 right, 14 wrong, and the rest tied or
without a candidate. It isn't reliable enough to name things; at most it's
supporting evidence.

## 6. Translation keys as attributes

There are 9,249 keys in 2233 (`DIRECT_MESSAGES`, `MEMBERS_HEADER`, …), but only
64.6% survive to 2498, against 77% for ids. They could be a fallback attribute
(`[text-key=DIRECT_MESSAGES]`) for elements with no id, but not the main API.

## 7. Source file paths

Only 5–7 `.rs` paths per build, crate-relative (`src/chat/message_row.rs`).
Not usable.

## 8. Check selectors at patch time

The current user sheet's hide rule on 2498 is

```css
box:has(> :where(#dm-shop-row-anchor, #dm-nitro-row-anchor, #dm-quests-anchor)) { display: none; }
```

Checking its names offline against 2498:

| id | 2233 | 2498 |
|---|---|---|
| `dm-shop-row-anchor` | yes | yes |
| `dm-nitro-row-anchor` | yes | yes |
| `dm-quests-anchor` | **no** | **no** (never existed; `dm-quests-ix`, `dm-quests-li-ix` do) |
| `dm-quests` | yes | **removed** |

So two of the three ids still exist: the rule fails for a structural reason, not
a naming one, and the third id was a typo all along. A patch-time report listing
"`#dm-quests-anchor`: no such id in this build" would have pointed at both.

**Proposal:** `bd patch` checks every id, class and type in `custom.css` and
themes against the build's lists, and reports the ones that can't match.

## 9. A third build: canary 2.0.100809

The latest canary, also stripped, was compared with 2498. It isn't a direct
successor: it has 2498's new ids (`dm-shop-row`) but still has `dm-quests`.

| kept from 2498 | |
|---|---|
| ids | 93.6% |
| translation keys | 89.9% |
| design tokens (`text-primary`, …) | 657 on 2498, 718 on canary |

Type names, checked against 2233's named types:

| | 2498 | canary |
|---|---|---|
| view short names | 763 / 789 | 753 / 789 |
| component short names | 812 / 907 | 860 / 907 |
| component full paths | 754 / 997 | **544 / 997** |

Short names hold; full paths don't, because Discord keeps splitting crates.

## 10. Can classes come from type names without symbols?

Phoenix keeps each view's and component's type name as a string (GPUI's
`ViewElement<T>`), so this was tested on a live 2498 instance:

- **Views: yes.** BD reads the name from the view element at runtime and learns
  its offset by voting each launch, so there's no fixed offset and no symbols.
- **Components: no.** One hook on `AnyElement::request_layout` (every element
  passes through it), with a vote per element type, named 5 of 51 components on
  screen, and **3 of those wrongly**. The name sits after the whole component
  struct, so its position differs per component. The only function that
  receives it is compiled once per component, so it can only be found through
  symbols again.

## Decision (2026-12-05)

A class exists only if the running app hands BD the name. No hosted per-build
lists, no inferred names, no module or crate classes.

| Layer | Use | Example |
|---|---|---|
| Design tokens | colours everywhere | `--background-base-low` |
| Ids | specific UI parts | `#dm-item` |
| Groups | Discord's own group names | `.friend-row` |
| View classes | the view's short type name | `.dm-row-view` |
| Id-prefix classes | the box around ids sharing a prefix | `.active-now` |
| `[view]`, `[component]`, `[element]` | full paths, debugging only | `[component$="::Avatar"]` |

On the 2498 Friends page this gives 21 view classes and 3 id-prefix classes
(`.guild-badge`, `.dm-name`, `.active-now`).

Next:

- translation-key selectors for text (`text[key=DIRECT_MESSAGES]`);
- the patch-time selector check (idea 8);
- if Discord ever stops shipping type names, view classes stop matching; ids,
  groups and tokens keep working.
