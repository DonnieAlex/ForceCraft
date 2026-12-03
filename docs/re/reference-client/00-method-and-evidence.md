# reference client 2025.4 client — method and evidence

Status: REA/Ghidra static pass · 2026-11-26 · companion to
`docs/gui-parity-roadmap.md` (the roadmap remains the product document; this
directory is the mechanics knowledge base).

All statements below are static observations of a shipped binary. No client was
launched, no server contacted, no vendor asset was extracted or reused.

Companion: [`../reference-binaries-audit.md`](../reference-binaries-audit.md)
covers the shipped server, proxy and broker binaries.

## 1. Target

| Item | Value |
|---|---|
| Path | `/home/alessio/reference client-2025.4.2881463/bin/reference-client binary` |
| SHA-256 | `8c0915d7e2d000b0ce8c368fb31bc6b6797a288c43b2889f1b92e7505303aec4` |
| Size | 32,066,496 bytes |
| Format | ELF64 x86-64, PIE, dynamically linked, not stripped |
| Toolkit | Qt 6 Widgets + Qt WebEngine, C++ |
| Symbols | 92,201 defined symbols; 79,845 Ghidra procedures |
| Provider | Ghidra 12.2 via REA; auto-analysis reported complete |
| Checkpoint mode | disabled (ephemeral Program). No annotations were written; original bytes untouched. |

## 2. What was actually run

| Step | Result |
|---|---|
| `open_binary` | instant (target binding only) |
| First Ghidra query (`list_procedures`, summary) | **succeeded after 554,725 ms (~9 min 15 s)**; cold import + auto-analysis + bridge readiness |
| `list_procedures` | 79,845 procedures, coverage exhausted |
| `search_procedures` | used for symbol discovery (literal names) |
| `procedure_pseudo_code` + `inspect_analysis_view` pages | ~45 functions decompiled and read |
| `xrefs` / `resolve_containing_procedure` | string and table cross-references |
| `search_strings` | settings keys, labels, resource paths, shortcut families |
| `read_bytes` | **failed for the tab-command static table** (0 bytes returned at `0x1b50b00`); the table was therefore read from decompiled field stores rather than raw memory |
| `binary_session` | provider availability and limits |

The prior 330 s timeout was purely the cold-import deadline. With the raised
budget the import completed and every later query was fast.

## 3. Coverage and confidence

| Area | Coverage | Confidence |
|---|---|---|
| Window/region construction, splitters, tab widgets | decompiled constructors and init paths | **high** |
| Tab lifecycle (add, close, float, dock, tear-off) | decompiled handlers | **high** |
| Per-tab toolbar swapping | decompiled `updateToolbar` | **high** |
| Tab/page persistence keys and defaults | decompiled read/write paths + key strings | **high** |
| Column model defaults and persistence | decompiled `ColumnList`, `PreferenceHeaderView` | **high** for mechanism, **medium** for per-view default sets |
| Action enablement architecture | decompiled `CmdAction::validate`, `FolderView::customizeAction` | **high** for mechanism, **medium** for every predicate |
| Default tab shortcuts | command descriptor table stores | **high** on values, **medium** on one duplicate |
| Bookmark/favorite-connection shortcut families | decompiled static initializer | **high** |
| Submit/resolve/shelve dialog structure and states | decompiled init/validation paths + keys | **high** for structure/keys, **medium** for every branch |
| Preference page list and order | decompiled `addTabWidgets` | **high** |
| Persistence file/key inventory | string tables and accessors | **high** for observed keys; not every key is exercised |
| Runtime timing, exact pixel metrics, translations | none | **unknown** |

Not established: runtime ordering of queued signals, exact predicate outcomes
for every selection combination, full vtable ordering, and Qt metaobject
property order for each object type (see §5).

## 4. Evidence index (function → address → REA evidence)

REA evidence IDs are `procedure_pseudo_code` parent records in this session.
Addresses are Ghidra default-space virtual addresses.

| Function | Address | Evidence |
|---|---|---|
| `UIWorkspace2::buildUI` | `0x9c1400` | `ev_744ebcc357367b584ef2bd953ee2df0c2e43199c70e3e1cebb054d5d55e11633` |
| `UIWorkspaceWidget::UIWorkspaceWidget` | `0x9c9c30` | `ev_a760264b58debf5620b95a4ffbea02ae05e52dc872312b52da01ecfbf00990cf` |
| `UIWorkspaceWidget::initSizes` | `0x9c7140` | `ev_ca78cb26f52a0d4eb78cc42589c98f1d896e873128b2f257a987a26563cf3e8b` |
| `UIWorkspaceWidget::enablePage` | `0x9c68e0` | `ev_9a79dad7a73fdcfd56a643b904ad23ca852a43934e15eb3c92c68be65f77be71` |
| `Gui::MainWindow::MainWindow` | `0x7554c0` | `ev_e631a91003dfe0805c6f4a69934a97b7957d34ae58ffbc4ee9e40b58ce5d5c9a` |
| `UIWorkspace2::handleCommand` | `0x9c1250` | `ev_62d882ae2e6ecbbb964f3b48babf5b2e0baae2d1252f9e04bc4e34dca239ee89` |
| `ExtendedTabWidget::ExtendedTabWidget` | `0xe350d0` | `ev_e16394700e0e17684f301b4b0b72343d3bdc1de22286f9b7507842d78b144492` |
| `ExtendedTabWidget::updateToolbar` | `0xe348e0` | `ev_91798b1676e2c06bd068e491eb1761afbb60a04ac5b5a326779083f172dc4341` |
| `UITabWidget::UITabWidget` | `0xd5e8a0` | `ev_8cf1d2909052ab816fe2cf6b6c2efb47b229804508e317ce9416afc0889c84c4` |
| `UITabWidget::init` (restore) | `0xd5f1a0` | `ev_a8d42a9c26643115731bd68009462a41ea40c358e54226e692183bd14b33d9ea` |
| `UITabWidget::addPage` | `0xd5eaf0` | `ev_e8f0c7a8d5b98addff6d8cb079b69247c3c3300cd69ba1802f93627844bb14aa` |
| `UITabWidget::handleContextMenu` | `0xd5d910` | `ev_edcbe0e05135626e69c17f576e8787f5a77a7f8a0e5813f94cb9d8f9fd1f0b53` |
| `UITabWidget::handleDockWidget` | `0xd5dfb0` | `ev_e55d57c822b89ee20f3310d86ec0c1109b000f0772ffab05621936a1207b9920` |
| `UITabWidget::tearOff` | `0xd5d1e0` | `ev_86b918a49fff781fdd76714b97be3a30db095771cca3016c328de1ff0223a60b` |
| `UITabWidget::undockTab` | `0xd5e0e0` | `ev_c0cbdbae8b73222dca7405253fb71bbb68d67db8179f7d069dc0c1977552bd3a` |
| `UITabWidget::writeTabsToSettings` | `0xd5dbd0` | `ev_c17b4f36e6111d58698df14baaf9134ba2008bfc50b9e106054ff5331a92ed05` |
| `UITabWidget::willRemoveTab` | `0xd60690` | `ev_5c4f5f8532a27548a71c83e5ac076be362a16d9fa4f4ab390f15eecb8c76f560` |
| `UITabWidget::prefsPathVisibleTabs/Current/Floating` | `0xd5d2c0`,`0xd5d2e0`,`0xd5d300` | `ev_5639b1d829938888d21ea6ba9468b9275c96dabf09e0ded683935cc82f83c7d8`, `ev_0a50db0094c36e2539e89dcb103b0bbdaa8e2435125ea2ce167e0e809220c3bf`, `ev_3088e5848e3918565ae8099f29640f4e1e139e596d1554db37a8366ae90245d2` |
| `UITabFloater::init` | `0x7a82a0` | `ev_06d4d728c43f71697da4ef0852681655cfe92dc27eb653bfb826da3517f5320a` |
| `UITabFloater::openFloatWidget` | `0x7a84e0` | `ev_520f6fbc199c7639b998307688a05023629484b6747cb77fc82397a8c464844b` |
| `UIFloatWindow::dockTab` | `0xb13ed0` | `ev_6c54de6997f4b34b5d714d0a2ebcbb4dd65fbfdaa006ba4a1a0e7bf26e410753` |
| `Gui::WindowManager::registerWindow` | `0x74ce20` | `ev_2318a02f20910f33566a2ee338f8292a0fbaa1d532940cab85580c280e5e06eb` |
| `Gui::WindowManager::checkSavedGeometry` | `0x74b3d0` | `ev_d43eecba4892202721f8d376442474b136caa91f6d9396a038b690304607fb64` |
| `Gui::PreferenceHeaderView::saveHeaderState` | `0xaada00` | `ev_45b537ee9ac4ccae09b45a1839b23805ec84759defee742233774b4bffa77f48` |
| `Gui::PreferenceHeaderView::restoreHeaderState` | `0xaae6e0` | `ev_e91f1efe1def6d35c6c5dd0bc7cb4062620047896a705134987562b4d93145fb` |
| `Obj::ColumnList::setFromPropertyList` | `0xfc1b20` | `ev_f3a66592b8dbcfba50a021c6401e4a3de02de6db6f02464167579d23557dda31` |
| `Obj::ObjectTypeRegistry::propertyKeysForLists` | `0x1074780` | `ev_e842105057c0fe82498276f19bccaca0a4c912d3c3345ce5aeec3047fdf643ea` |
| `MainWindowCommands::DefineTabCommands` | `0x756e20` | `ev_5668741a3d480edc4d8355cc00cbe294c7681ebbc0db3417e6de024a6baf5845` |
| `MainWindowCommands::DefineMainWindowCommands` | `0x757b30` | `ev_d66d5902266a12f48b348d22939ad999a9151eab67d9195e59bdf8bbba5f8114` |
| `MainWindowCommands::DefineApplicationCommands` | `0x7567d0` | `ev_4b2f076c265564aeb0106337dd6370a8d7dd19853f2995761892ffe67b886e68` |
| `_GLOBAL__sub_I_ShortCutCmds.cpp` (bookmark/favorite keys) | `0x645b50` | `ev_c023c2ef3039db1dd7bc1b624b7ceb76fc133709496897d67ae203a4e9388a12` |
| `CmdAction::validate` | `0xe89670` | `ev_9ed20b38b439eaddf2734d365ceda85c3f2e7e2184d4200398ded1b5321113c1` |
| `FolderView::customizeAction` | `0xbe7cf0` | `ev_2992895569bacfca59c9d6be7fb416864ca4368de123e85e065dd43a2389d3d0` |
| `UISpecList::Create` / `init` | `0x79f530`,`0x79df70` | `ev_679e7ccaa428e9322c968e5543c52cb553c75a6d35f7e178caa7e9959bebf8ed`, `ev_fe5ed6afbd7ae6ca098b5b9fc0fb318f4278a91e9fdb5443fe7eee8845bbded2` |
| `UISubmitWindow::init` | `0x8dc4f0` | `ev_c08a3a74194adec6998f28811e1225a710f21c0896dfe4300e577a3e30150461` |
| `UISubmitWindow::checkSaveChange` | `0x8d0f70` | `ev_f26cc6a2825fd78e425a66510d53bc33ccff5bf77b2af56bd492ca9153b56e63` |
| `UISubmitWindow::changeSubmitted` | `0x8d5890` | `ev_de510ed22e96c6fe070e2dea2d5c29bdd1e9a6239ea02f990abcf8091067bb4b` |
| `Gui::PendingChangeDialog::PendingChangeDialog` | `0x77e300` | `ev_7a7b28a923345f12d0cf1eff1a1f8b3bf90344a99579ac937f1a40dd8118520c` |
| `ShelvingDialog::ShelvingDialog` / `layoutDialog` | `0x88fb70`,`0x88d470` | `ev_204fce721fa6733c279c80f5200bbab2d80c5423d7bb6c2ea18065166d21cc30`, `ev_1b55ae36d2b6510635d564f8af03e0aceac01dfa349f6d632469215c07c61e95` |
| `ResolveDialog::init` | `0x859c00` | `ev_0109f9e6a0d857e1395a5daaf6ca9b44c794e9f4e0b44268ea66d104cb82d2dc` |
| `TLVWindow::init` | `0x961b80` | `ev_137dff81a6fe39fdb8ab0e1dc116657d27404cd5aa76f9814fceb3b5100f2cce` |
| `UIDiffDialog::UIDiffDialog` | `0xc0c500` | `ev_a79d63a8bf2c61f4c6b5bc2b3e27dabe8ea831c6cb875e5c141f86db02502923` |
| `reference clientPreferencesDialog::addTabWidgets` | `0xc60420` | `ev_9e4cc56687315c2ae131899adc4a5c329e323088c53ba998d8fc944a8d38c842` |
| `Gui::ShortcutManager::populateStaticList` | `0xa8cf10` | `ev_fdc17e40a2825a0b87d2fc0288a9ae22382ea82a50e09d4be40d129d08ab3a38` |
| `UITabWidget::handleCommand` | `0xd60570` | `ev_54b182a9bf19e745e658c2333febfba652e4f0798a84ccb49b4f288809e67e44` |
| `ExtendedTabWidget::keyPressEvent` | `0xe35a20` | `ev_12b3e6e1c3b4c0da811a0c0afef2c9e26cec3750211154bc10725f6ea6acbe5f` |
| procedure inventory (79,845) | — | `ev_578cee044d07ba0f90b5ce71683db66601967cb150fb016a65bb28fd5686089e` (summary `ev_f4504c1e4325910e07f34849aa8180752fa77be44c20b8517b78923a4af9b3b4`) |

String literals were located with `search_strings`; their addresses are cited in
the chapters (e.g. `0x1535910` for the header-state key). They are data, not
instructions.

## 5. Residual unknowns

1. No Qt metaobject dump was performed, so the exact default **column order**
   per object type is derived from the documented mechanism (meta-property
   order) rather than enumerated. Per-view column inventories in
   `03-views-columns-filters.md` therefore combine recovered property labels
   with the mechanism and are marked medium confidence.
2. The static tab-command descriptor table could not be read as raw bytes
   (Ghidra block read returned zero bytes). Shortcut values were recovered from
   the decompiled field stores and their per-entry order; one entry (Ctrl+8)
   appears twice, which may be a real duplicate or an artifact of the
   decompiler's overlapping global naming.
3. Predicate outcomes of `customizeAction` are established for the file/folder
   view and the generic command handlers, not for every view class.
4. No runtime observation: refresh timing, actual double-click dispatch and
   real drag-drop results remain inferred from code structure.
5. Ghidra 12.2 known defect notes for AArch64 switch tables and clang -O0
   x86 switches do not apply to this MSVC/Linux build's observed hot paths, but
   they remain declared provider limitations.
6. Translations and non-English labels were not assessed.
