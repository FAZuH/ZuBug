## [0.6.1](https://github.com/FAZuH/ZuBug/compare/v0.6.0...v0.6.1) (2026-12-24)


### Bug Fixes

* **ci:** retry docker pushes in the release workflow ([fc521d3](https://github.com/FAZuH/ZuBug/commit/fc521d35d9c3b71bb8406f87bcd362931a3c6aca))
* **scripts:** skip npm lock files in the version literal check ([df636e6](https://github.com/FAZuH/ZuBug/commit/df636e6d28b8f98185e21fa9e12166e1b84f70c7))
* **web:** keep the kind filter to one row ([d72be3a](https://github.com/FAZuH/ZuBug/commit/d72be3ad7969f95397e9de5c003f6ec1066c142c))

## [0.6.0](https://github.com/FAZuH/ZuBug/compare/v0.5.1...v0.6.0) (2026-12-24)


### ⚠ BREAKING CHANGES

* turn the board tools on and drop the plugin's lane notices
* **configs:** coordinate hunt work through board tasks instead of lanes

### Features

* **configs:** coordinate hunt work through board tasks instead of lanes ([8fe450b](https://github.com/FAZuH/ZuBug/commit/8fe450b064a897d8f5042552a460a3696baa5654))
* **deploy:** run the Agent Board at /board/ behind ZuBug's login ([5e1f330](https://github.com/FAZuH/ZuBug/commit/5e1f330456fe711e03a252ffa73d138c15bb420e)), closes [#301](https://github.com/FAZuH/ZuBug/issues/301)
* **plugin:** board tools and notices on a pinned lib, off by default ([1bbca58](https://github.com/FAZuH/ZuBug/commit/1bbca58d51bb06a4239e4231f57b05780e2bdebb))
* **plugin:** use zb's saved login for the workspace's server when the plugin has no settings ([fb9c0e0](https://github.com/FAZuH/ZuBug/commit/fb9c0e07d5e31fadb6e54ac416c18838b442c53a))
* **scripts:** move open lanes to the board at the switch ([77d5796](https://github.com/FAZuH/ZuBug/commit/77d5796348fcb278ef003b873b848ae616a5e69a))
* turn the board tools on and drop the plugin's lane notices ([f640394](https://github.com/FAZuH/ZuBug/commit/f6403949152d3462f46c3c1ddfc69ae415748bab))
* **web:** add GET /api/auth/check for a reverse proxy ([e7deadb](https://github.com/FAZuH/ZuBug/commit/e7deadba476ba1337e255f707e4388b9964d06b3)), closes [#301](https://github.com/FAZuH/ZuBug/issues/301)
* **web:** redesign the overview page ([87d6147](https://github.com/FAZuH/ZuBug/commit/87d6147d39b45f32b39a6d0aaeba6770c54b8536))
* **web:** redraw the claim timeline and the work list ([1a39595](https://github.com/FAZuH/ZuBug/commit/1a395953a527cb1d6d991ed59dcae6e827b8a1a6))
* **web:** show agents as a live state chart with an inspector ([1dac860](https://github.com/FAZuH/ZuBug/commit/1dac8605512d5806af0a7b1068529228ffea089b))
* **web:** show board tasks beside lanes ([4934dc9](https://github.com/FAZuH/ZuBug/commit/4934dc9a83c92e2ef4c045580701575583a74d8b))
* **web:** show live agents and work from one shared source ([9bddecb](https://github.com/FAZuH/ZuBug/commit/9bddecb351949d5e6ce2cfe8d7122d39e6ced0c6))
* **web:** show whose lease ran out, and only states that really happened ([08f0858](https://github.com/FAZuH/ZuBug/commit/08f085824f0c68077e9456b38d10e788b3cc04b4)), closes [#231](https://github.com/FAZuH/ZuBug/issues/231)


### Bug Fixes

* **deploy:** check the board script in CI and state what a failed restore keeps ([f48b83d](https://github.com/FAZuH/ZuBug/commit/f48b83d5e53724f9c27becdc0043017a638547a2))
* **plugin:** keep claim start and machine on ended tasks, drop progress on release, and document the task labels ([0fd9412](https://github.com/FAZuH/ZuBug/commit/0fd94124c8af86addfcad77375350bfcb781745f))
* **plugin:** keep the plugin up on a bad board address, and leave nothing under a renamed session's old name ([a01ac9e](https://github.com/FAZuH/ZuBug/commit/a01ac9e939e9d55c942c4c1fde1c1f27c6a189af))
* **release:** allow version-files and manifest literals in the version guard ([d1fce5d](https://github.com/FAZuH/ZuBug/commit/d1fce5ddfbd25642edabdfb6ec14d763f985c287))
* **scripts:** list open moved tasks on --ended, map requires to needs, and test the switch script ([571d5df](https://github.com/FAZuH/ZuBug/commit/571d5df30fbcbd7c328325fb77167f304bb7c48a))
* **scripts:** name every lane a stopped switch run holds, with or without a task ([0a6e443](https://github.com/FAZuH/ZuBug/commit/0a6e443b4d1a7c44139f6abea9e1a8401dfe4333))
* **scripts:** name lanes a stopped switch run still holds on --ended, and correct the permission docs ([aab6af9](https://github.com/FAZuH/ZuBug/commit/aab6af9a326fcb4b948d45d933531d2e36ba21c7))
* **server:** separate MCP stream budget from request connections ([01306f7](https://github.com/FAZuH/ZuBug/commit/01306f70e6e05f05ffd9e3cf26f2355d62a60fcf))
* **web:** show work moved to the board only once ([e8e44e9](https://github.com/FAZuH/ZuBug/commit/e8e44e9e51203749d8ad994c64889c175a91f594))
* **zubug:** read web message control from text ([f07117f](https://github.com/FAZuH/ZuBug/commit/f07117f1b4441babba90792eff6a2a7758105cee))

## [0.5.1](https://github.com/FAZuH/ZuBug/compare/v0.5.0...v0.5.1) (2026-12-22)


### Bug Fixes

* **cli:** cap MCP execution timeout in generated connect entry ([db2c880](https://github.com/FAZuH/ZuBug/commit/db2c8802d43631fea1cd6d3b51b7803f1435aa47))
* **cli:** echo request ids and bound mcp proxy requests ([d22775c](https://github.com/FAZuH/ZuBug/commit/d22775c507260161c9fd03b60f28a47c504f46c5))
* **install:** stop claiming the release download needs GitHub auth ([0286f85](https://github.com/FAZuH/ZuBug/commit/0286f850825e0adaa37166bbf682c678ad9bbd98))

## [0.5.0](https://github.com/FAZuH/ZuBug/compare/v0.4.0...v0.5.0) (2026-12-22)


### ⚠ BREAKING CHANGES

* finding records are addressed by directory; drop legacy JSON file detection
* **plugin:** follow the MCP tool renames and keep old servers working
* **mcp:** the old MCP tool names are removed without aliases. A node's
server and agent definitions must be updated together.

### Features

* finding records are addressed by directory; drop legacy JSON file detection ([4369c2f](https://github.com/FAZuH/ZuBug/commit/4369c2f4a3edf539e50bb2f4194834af97557165))
* **mcp:** add interactive finding review picker ([e56cba3](https://github.com/FAZuH/ZuBug/commit/e56cba3d89227edb10747befb074094e612e226a)), closes [#276](https://github.com/FAZuH/ZuBug/issues/276) [#277](https://github.com/FAZuH/ZuBug/issues/277)
* **mcp:** replace the 93-tool surface with 24 task tools and opt-in toolsets ([063cf0b](https://github.com/FAZuH/ZuBug/commit/063cf0b34d5d18a11c13a315acd63f254c044948))
* **release:** automate single-source version bumps ([ed90303](https://github.com/FAZuH/ZuBug/commit/ed90303798afec12970b92a70c69dff9ec138bb1))
* **scripts:** add deterministic synthetic store seeder ([83017e3](https://github.com/FAZuH/ZuBug/commit/83017e30d373649cc32016cd20ddc686de2dd5ab))
* **scripts:** add one-command local dev stack and smoke test ([5227dd7](https://github.com/FAZuH/ZuBug/commit/5227dd750fcc7aa5726cdc9137fe9be4acb96892))
* **web:** add multi-select, combobox and sortable head controls ([c854d67](https://github.com/FAZuH/ZuBug/commit/c854d67305f8322c2f9ebc80320cece29821b987))
* **web:** multi-value list filters, whitelisted sorts and values endpoint ([a9e2c05](https://github.com/FAZuH/ZuBug/commit/a9e2c053fd5a937bec2bbee9e096b3ac7f7b6c3b))
* **web:** wire filters, autocomplete and sorting into list pages ([c26b9cd](https://github.com/FAZuH/ZuBug/commit/c26b9cd018c96eeb91f9a73cab9b0bab8516950d))


### Bug Fixes

* **agents:** grant the renamed MCP tools with rules that match ([b6f7062](https://github.com/FAZuH/ZuBug/commit/b6f706281fa901826f0471a06a231f7e712d2bcd))
* **agents:** let hunters record hunts and read every page of a list ([91e444c](https://github.com/FAZuH/ZuBug/commit/91e444cb4be6f0de88ff451c670cc72481a6f774))
* **ci:** match manifest cache path list between save and restore ([af7991f](https://github.com/FAZuH/ZuBug/commit/af7991f8866e7886f6426442670bc08c498ea664))
* **ci:** provide binary-name to build and align manifest cache key ([e8b7b23](https://github.com/FAZuH/ZuBug/commit/e8b7b23987dc11a63c585468ebb62aaf9d7f98d0))
* **ci:** scope version guard base diff and harden release workflows ([0f184a2](https://github.com/FAZuH/ZuBug/commit/0f184a26dd09867dda180b7f72c93607f7f7a5ad))
* **ci:** stop running CI twice on release pushes ([93ad811](https://github.com/FAZuH/ZuBug/commit/93ad81106dddbccc0f53104a0a9bac144be9423e))
* **dev:** drop stale demo, make lint non-mutating, run locked tests ([2a1dbe4](https://github.com/FAZuH/ZuBug/commit/2a1dbe4ec26f4b67835852f442300d52aa77c083))
* **mcp:** page cache records and ignore the client codemode parameter ([0758161](https://github.com/FAZuH/ZuBug/commit/07581610d8cc2f3b8bd780aa23ec9efe0d00cada))
* **mcp:** read long results to the end and search every finding field for prior work ([2849d6e](https://github.com/FAZuH/ZuBug/commit/2849d6e45f5bdf6a0123085d687c8e448b15e95b))
* **plugin:** follow the MCP tool renames and keep old servers working ([7ca18c0](https://github.com/FAZuH/ZuBug/commit/7ca18c0aa50ccb7791fea8c9a3eea9abbcb30c2b))
* **plugin:** name the new tools in notices and claim errors ([9698ca9](https://github.com/FAZuH/ZuBug/commit/9698ca9fce24e3097ed7c42d187568215c5937d4))
* **serve:** copy MCP UI assets into Docker build ([71809b1](https://github.com/FAZuH/ZuBug/commit/71809b190e0570e2cbc089251c0b9481db8e0c6a))

## [0.4.0](https://github.com/FAZuH/ZuBug/compare/v0.3.0...v0.4.0) (2026-12-18)


### Features

* add finding artifact list and show tools ([7fe08f9](https://github.com/FAZuH/ZuBug/commit/7fe08f978fec9b62d28030386f6fc414199f6148))
* make runtime directories configurable ([a42d4ea](https://github.com/FAZuH/ZuBug/commit/a42d4ea80e55a1ce7ed397e3637f38cefa1d79f5))


### Bug Fixes

* isolate compose and verify-zb directory env ([c3d1f29](https://github.com/FAZuH/ZuBug/commit/c3d1f29f61b62f5d034da66772e44d89af1d746d))

## [0.3.0](https://github.com/FAZuH/ZuBug/compare/v0.2.0...v0.3.0) (2026-12-18)


### ⚠ BREAKING CHANGES

* **sync:** finding sync-setup no longer accepts --host, --server-dir or --remote-url, and finding fetch-blobs with its ssh/rsync flow is removed. Configure server.origin or pass --url with an http(s) origin, and save the serve token with zb auth login before syncing finding repos.

### Features

* **finding:** compact text rows and cap finding search output ([f226028](https://github.com/FAZuH/ZuBug/commit/f2260288a6edc769b30e8988fb0c5298e9905f30)), closes [#237](https://github.com/FAZuH/ZuBug/issues/237)
* **finding:** return the rendered report body from finding show ([d78669f](https://github.com/FAZuH/ZuBug/commit/d78669fd5c135936fdfb3163f4806b0d65d8d45c)), closes [#248](https://github.com/FAZuH/ZuBug/issues/248)
* **ledger:** add not_escalated verdict ([5996c34](https://github.com/FAZuH/ZuBug/commit/5996c345323bfa1a4a4a364f247be7628a01e607)), closes [#245](https://github.com/FAZuH/ZuBug/issues/245)
* **ledger:** add partial and escalated verdicts and document the set ([e385df1](https://github.com/FAZuH/ZuBug/commit/e385df17574f5c24e3575f8cea50f746fd273820)), closes [#239](https://github.com/FAZuH/ZuBug/issues/239)
* **mcp:** return compact text from finding_search and opt-in JSON ([f05f330](https://github.com/FAZuH/ZuBug/commit/f05f3304917098645c015536b1df79b5722d8b96)), closes [#241](https://github.com/FAZuH/ZuBug/issues/241)
* **plugin:** add the ZuBug OpenCode plugin core ([e0bd2af](https://github.com/FAZuH/ZuBug/commit/e0bd2afc4a58ffd924331f19af650119f366750f)), closes [#226](https://github.com/FAZuH/ZuBug/issues/226) [#226](https://github.com/FAZuH/ZuBug/issues/226)
* **plugin:** hard-gate tool calls while an agent is paused ([cf24995](https://github.com/FAZuH/ZuBug/commit/cf2499525d43ae904557550b86ee61e1e0f99111)), closes [#230](https://github.com/FAZuH/ZuBug/issues/230)
* **plugin:** inject claim-expiry and control notices into the agent session ([bf0f45d](https://github.com/FAZuH/ZuBug/commit/bf0f45d4fad0f671bedd0425531e9e9792ee7bed)), closes [#228](https://github.com/FAZuH/ZuBug/issues/228)
* **plugin:** report hunter presence heartbeat to the ZuBug server ([4d8f749](https://github.com/FAZuH/ZuBug/commit/4d8f749804d5d28d71f0f4334bfe7a83a67289cc)), closes [#227](https://github.com/FAZuH/ZuBug/issues/227)
* **plugin:** wake idle hunters when a lane is assigned to them ([3271362](https://github.com/FAZuH/ZuBug/commit/3271362005b2a716b9248e2de132dfd6c7300717)), closes [#232](https://github.com/FAZuH/ZuBug/issues/232)
* **server:** addressed agent events channel with claim-expiry producer ([0b9a185](https://github.com/FAZuH/ZuBug/commit/0b9a1855301056b82c82cc8aa7f000304b86fb7b)), closes [#224](https://github.com/FAZuH/ZuBug/issues/224)
* **server:** agent presence registry with agent_status and /api/agents ([5b44905](https://github.com/FAZuH/ZuBug/commit/5b4490531f9b1ebd46cc37abf4ccc98970ad4acb)), closes [#223](https://github.com/FAZuH/ZuBug/issues/223)
* stand alone without the FAZuH/agent install ([72c81f7](https://github.com/FAZuH/ZuBug/commit/72c81f7640a1e6b2b843aac8b76b7dbd9b90d888)), closes [#261](https://github.com/FAZuH/ZuBug/issues/261)
* **sync:** drop ssh finding sync and use the authenticated git endpoint ([d6becc9](https://github.com/FAZuH/ZuBug/commit/d6becc9d4aa2f54c64ceac305aa164912d14b855))
* **web:** agent control commands and agent panel ([773a9eb](https://github.com/FAZuH/ZuBug/commit/773a9eb7cdf053b1ec282ea331fea896306aed3b)), closes [#225](https://github.com/FAZuH/ZuBug/issues/225)


### Bug Fixes

* **ci:** scope tear-pbt time budgets for heavy webauth property tests ([f718781](https://github.com/FAZuH/ZuBug/commit/f7187813691322edf655fcf562f18b69bb859e47)), closes [#220](https://github.com/FAZuH/ZuBug/issues/220)
* **cli:** write the stable current zb path from mcp connect ([8e25982](https://github.com/FAZuH/ZuBug/commit/8e25982ac046e8771ec3aafb162cc7a0f4b2d4a2)), closes [#258](https://github.com/FAZuH/ZuBug/issues/258)
* **hunt:** materialize lane handoff on release and clear it on progress ([c065b6b](https://github.com/FAZuH/ZuBug/commit/c065b6b37a8a05b76dfe57429e427c3960f57f01)), closes [#222](https://github.com/FAZuH/ZuBug/issues/222)
* **ledger:** return the created entry from ledger_add ([386e080](https://github.com/FAZuH/ZuBug/commit/386e080256dd24cecd173273fe4c255e86c1fd7f)), closes [#234](https://github.com/FAZuH/ZuBug/issues/234)
* **path:** reachable store paths and no trailing newline ([ec215bd](https://github.com/FAZuH/ZuBug/commit/ec215bd3eff16a88639f75d44d3d4ddca84f9a62)), closes [#236](https://github.com/FAZuH/ZuBug/issues/236)

## 0.2.0 (2026-12-16)


### Features

* add finding commit kind for on-disk finding.json ([85e9372](https://github.com/FAZuH/ZuBug/commit/85e9372daf535f93b46e8547b9c54de3af625f7f))
* add routed pages, finding report, and Split Metro workflow diagram ([69b82f4](https://github.com/FAZuH/ZuBug/commit/69b82f4832ce791a10c7d02ee8d5e3f08b3bafd4))
* add zb-web read-only API over the store ([b3d67ee](https://github.com/FAZuH/ZuBug/commit/b3d67ee0b0eb8c894d0c69cabbee26c01b885129))
* add zb-web shadcn ops console UI ([e80fa95](https://github.com/FAZuH/ZuBug/commit/e80fa956b6b9b560310d86ecd60bd168db3e5f99))
* align API semantics with zb and add overview/events endpoints ([0834e36](https://github.com/FAZuH/ZuBug/commit/0834e3655af23e01d726ec377a304f9f656d478c))
* **commands:** add built-in /hunt and /chain standing prompts ([b21507d](https://github.com/FAZuH/ZuBug/commit/b21507db2e7aada06eabccb12f09808de8210229)), closes [#212](https://github.com/FAZuH/ZuBug/issues/212)
* **configs:** add finding-sync skill ([4d6ee2e](https://github.com/FAZuH/ZuBug/commit/4d6ee2e97e2cb5ce68857305fb302a11720c7e99))
* **configs:** add PoC video content rules ([2f5c121](https://github.com/FAZuH/ZuBug/commit/2f5c1213b3104a025766eb7e00a7d8650efd736f))
* **configs:** add poc-video agent to the reviewer profile ([444cea8](https://github.com/FAZuH/ZuBug/commit/444cea88d758fef4193fe3a940a04d5c60f0c0f1))
* **configs:** add poc-video-production skill ([0948e0e](https://github.com/FAZuH/ZuBug/commit/0948e0e04f5f4d7cec1a47f7797a7cce3d872f57))
* **configs:** add scout and environment agents ([e6f97c3](https://github.com/FAZuH/ZuBug/commit/e6f97c346f340c99f5705eb30ce735d453ee2596))
* **configs:** add the review-desk primary agent ([5180711](https://github.com/FAZuH/ZuBug/commit/51807111f3820ee2cfcc1175e1feda96bb8fb6c1))
* **configs:** add vector-based severity, screenshot review and attachment rules ([ba1ba42](https://github.com/FAZuH/ZuBug/commit/ba1ba42a12d6607c01f45e54f78850e89892bb16))
* **configs:** add zb gc systemd timer templates and runbook ([d21b4fb](https://github.com/FAZuH/ZuBug/commit/d21b4fb46fddf86cd365b0c10a834c22afb7bf8d))
* **configs:** canonical video take log and host-load check ([1680d00](https://github.com/FAZuH/ZuBug/commit/1680d00fc4869530349a8faa1d30185df781a530))
* **configs:** commit per completed finding change ([0afdf9b](https://github.com/FAZuH/ZuBug/commit/0afdf9b795c1bc8302fcb6d86216aefb0018a06d))
* **configs:** harden the PoC video capture workflow ([67d0926](https://github.com/FAZuH/ZuBug/commit/67d09261ec773422950109aca86d8c2d3d43c64c))
* **configs:** plain-language discord-notify title and summary ([eae810b](https://github.com/FAZuH/ZuBug/commit/eae810b0ca4a96c09123e17715b23c30055912c2))
* **configs:** receipt freshness, captcha and disk-light rules ([ed6edb6](https://github.com/FAZuH/ZuBug/commit/ed6edb68c38299d29b3c05d5604cfd057d981a10))
* **configs:** report missing payout band as not recorded locally ([c0e6dd3](https://github.com/FAZuH/ZuBug/commit/c0e6dd3b3827fde5f73e7e4c48474e1ca8ac80ca))
* **configs:** reshape the report form and drafting ([292802f](https://github.com/FAZuH/ZuBug/commit/292802fff56a414393ddb137dc288dba43d05d00))
* **configs:** retention close-out hooks and record.sh raw deletion rule ([89951bd](https://github.com/FAZuH/ZuBug/commit/89951bddeb2d80162012e8d852ef889fddc79792))
* **configs:** scout refreshes stale program snapshots on demand ([2b605bd](https://github.com/FAZuH/ZuBug/commit/2b605bd34b37fbbc9f4dddc654f2f83b50862db5))
* **configs:** ship agents, skills and templates from configs/ ([d6eec2d](https://github.com/FAZuH/ZuBug/commit/d6eec2dbdd23a53b5ba11305133ee0c74d52a5b4))
* **configs:** ship discord-notify as a workspace plugin ([dde7f17](https://github.com/FAZuH/ZuBug/commit/dde7f17d0d7e671e28487f18495c67562dd4afdc))
* **configs:** shorten discord-notify message, evidence shows finding directory ([200bfb9](https://github.com/FAZuH/ZuBug/commit/200bfb9549d59f46f4f7af7e681507a6482803d7))
* **configs:** tighten form text and evidence honesty ([0a9de8f](https://github.com/FAZuH/ZuBug/commit/0a9de8fa7dee78e7eeaceb8f6535d08a5595d91b))
* **configs:** tighten the review and hunt workflow ([c6051cb](https://github.com/FAZuH/ZuBug/commit/c6051cb3d788a5c8bf6cfe997ad70aebcf1526d3))
* **deploy:** add Docker definitions for the single zb serve image ([0c0599e](https://github.com/FAZuH/ZuBug/commit/0c0599e73c754f628009ef56b9324747d656339a)), closes [#201](https://github.com/FAZuH/ZuBug/issues/201)
* gate check enforces machine-readable scope exclusions ([1a0a460](https://github.com/FAZuH/ZuBug/commit/1a0a460631ed46f743b6a5cacc985a8576b94c66))
* install.sh + zb init rename + docs ([e035104](https://github.com/FAZuH/ZuBug/commit/e035104b0b1c35f46e7e4088e46687503a49003a))
* lane work board with focus/title, board filters and handoff lifecycle ([3b2eb43](https://github.com/FAZuH/ZuBug/commit/3b2eb43c353c74a985cfff938e3090c5da717cf0))
* **logo:** add ZuBug logo system and README header logo ([5ff498b](https://github.com/FAZuH/ZuBug/commit/5ff498b829b8cf87d645fd2d0fe5ce443579866b))
* one-command isolated workspaces in verify-zb control harness ([4117551](https://github.com/FAZuH/ZuBug/commit/4117551da86481e567f9b98571d9bc8111e6cee9))
* **skills:** add the triage-findings skill ([434cf0d](https://github.com/FAZuH/ZuBug/commit/434cf0dc59f1e0e77b60277bf32d2d5cfcc9f97a))
* **web:** show server version in sidebar footer ([c816038](https://github.com/FAZuH/ZuBug/commit/c8160383ebfcd573c11786921da774b4d89a910d)), closes [#211](https://github.com/FAZuH/ZuBug/issues/211)
* **web:** use the ZuBug mark and favicon in the web UI ([6bd122c](https://github.com/FAZuH/ZuBug/commit/6bd122c1c42d45d18e03880438e7d1812bfed56b))
* **workflow:** apply the workflow-improvements spec ([94a93e0](https://github.com/FAZuH/ZuBug/commit/94a93e081e56f550ac70190d83b4e2c3f39ed32d))
* **zb:** add command hooks with Discord webhook preset ([5011a49](https://github.com/FAZuH/ZuBug/commit/5011a495c8d9a05d89f7490249b6935d6f86bbc6))
* **zb:** add CVSS scorer, severity types, finding attach and report-id filters ([2e6596a](https://github.com/FAZuH/ZuBug/commit/2e6596a8d6b1ec97c4b7dfcd8b9af51c3d19fba7))
* **zb:** add finding commit with code-generated provenance body ([d84ca13](https://github.com/FAZuH/ZuBug/commit/d84ca136f0b01ea6c1fc739718fe9c508aed6148))
* **zb:** add HTTP MCP server, combined auth and stdio proxy client ([92ccddc](https://github.com/FAZuH/ZuBug/commit/92ccddc307485e78bb621f8a584cddcb3df7ac32))
* **zb:** add indexed prior-work search over findings and hunts ([ba42fc1](https://github.com/FAZuH/ZuBug/commit/ba42fc1020ada6bdbe16c3c55909614c2f1b2bff))
* **zb:** add lane claims with fencing, expiry warning and event log ([0fe87cc](https://github.com/FAZuH/ZuBug/commit/0fe87cc28645d80593c910cf828db011b35e8c94))
* **zb:** add lane load per-machine view and multi-machine policy ([a760a6a](https://github.com/FAZuH/ZuBug/commit/a760a6a0ae238c5a2880d4429fa36adc2902c8cf)), closes [#82](https://github.com/FAZuH/ZuBug/issues/82)
* **zb:** add lane parts, media materialize/submit and lane stats ([31d14eb](https://github.com/FAZuH/ZuBug/commit/31d14eb2b9d4c798eba11abf0a9e713be0e6f955))
* **zb:** add notify eligibility gate with duplicate protection ([5c2e221](https://github.com/FAZuH/ZuBug/commit/5c2e221841f53efa1e44467317d143d995f469c7))
* **zb:** add program repo-check for pre-lane repository eligibility ([f5a5d8c](https://github.com/FAZuH/ZuBug/commit/f5a5d8cafbdd45ef7ad9e34633b4fd0e14930b69)), closes [#158](https://github.com/FAZuH/ZuBug/issues/158)
* **zb:** add reviewer workspace profile and remote MCP connect mode ([6a5d0f2](https://github.com/FAZuH/ZuBug/commit/6a5d0f2c0b1f61e7a6dadc971455e843f62765e9))
* **zb:** add shared-cache registry with canonical mirror layout ([1d8a497](https://github.com/FAZuH/ZuBug/commit/1d8a4977b12be1152fb97f4d45cd872a5c411327))
* **zb:** add structured stage records with generated views ([7d13e0e](https://github.com/FAZuH/ZuBug/commit/7d13e0ec384e0c802f7ffa53a946b7281c948f4a))
* **zb:** add structured submission risk to finding records ([efd4e28](https://github.com/FAZuH/ZuBug/commit/efd4e284eb4674dec08a0ded992465ab2560188e))
* **zb:** add structured video record and zb video-check ([0d65c67](https://github.com/FAZuH/ZuBug/commit/0d65c6700cdc0b150b02b83b4d9418340bf2c3f9))
* **zb:** add the finding query surface ([df7abde](https://github.com/FAZuH/ZuBug/commit/df7abde929373ef359c1c8000c599458e5166b5f))
* **zb:** add the zb store CLI ([4762b95](https://github.com/FAZuH/ZuBug/commit/4762b950e193c4b4990d404add54733e9bc29b93))
* **zb:** add typed severity records with derived CVSS scores ([e2ae564](https://github.com/FAZuH/ZuBug/commit/e2ae56467e127c3851e6b6e6d5d28d9328f2da13))
* **zb:** add zb check finding FORM lint with warn plus justification ([ba3312f](https://github.com/FAZuH/ZuBug/commit/ba3312fd2af420f4b8ff816edc0db35ee9457f8e))
* **zb:** add zb gc plan, dedup, and sweep core ([2964210](https://github.com/FAZuH/ZuBug/commit/296421022f2b933103f16ffdc95ddcefb21c1079))
* **zb:** add zb mcp connect helper and wire into install.sh ([cc72dba](https://github.com/FAZuH/ZuBug/commit/cc72dba8081218ec587551cffa68c5fcf408b5a6))
* **zb:** add zb mcp stdio server with full tool parity ([e591a58](https://github.com/FAZuH/ZuBug/commit/e591a583e921f8015a750c7c667f3d991a1babc0)), closes [#12](https://github.com/FAZuH/ZuBug/issues/12)
* **zb:** add zb watch for lanes and events with inotify ([7c3bcbb](https://github.com/FAZuH/ZuBug/commit/7c3bcbb4987faae79553b6099512769fc691aff8))
* **zb:** add zb wiki reference commands and hunter router skill ([8aa669d](https://github.com/FAZuH/ZuBug/commit/8aa669d9ecd690664e7eb4094dcc0b230adbc023))
* **zb:** bind gate check to finding/hunt asset with --asset-from ([0b38f1f](https://github.com/FAZuH/ZuBug/commit/0b38f1fb4f3ad0a98c5de11fa71236a338e71ee7))
* **zb:** build and check evidence packs in Rust, retire shell script ([8f97e8c](https://github.com/FAZuH/ZuBug/commit/8f97e8c3a3c3e2d8ca03dc0fb06d1adc00848c08))
* **zb:** finding asset flag, install re-exec and doctor checks ([25af59e](https://github.com/FAZuH/ZuBug/commit/25af59e8d0a8edb818d691c0171c0a4b83afe582))
* **zb:** finding git history and workspace command links ([b80fb16](https://github.com/FAZuH/ZuBug/commit/b80fb165c2bed30e166867d62314f03ed8b2df85))
* **zb:** gate on the exact tested asset via zubug-scope ([16b7c2c](https://github.com/FAZuH/ZuBug/commit/16b7c2cc3c1238884b0d3a81acf992964432c9d5))
* **zb:** migrate finding records to schema v2 ([26fcd35](https://github.com/FAZuH/ZuBug/commit/26fcd358b4a1f23c4f173b38aaac313bf201c752))
* **zb:** move the store to SQLite ([667d1d1](https://github.com/FAZuH/ZuBug/commit/667d1d1c950959cd32e750fbf2f01bbc6c0040f5))
* **zb:** native git-remote finding sync, retire finding-sync rsync ([21714a3](https://github.com/FAZuH/ZuBug/commit/21714a3a9182fca0d41796a987995a9ee73e4f46))
* **zb:** parse Bugcrowd brief JSON and Hacker API for payout and scope ([657eb47](https://github.com/FAZuH/ZuBug/commit/657eb4790a806ada3c0a9284859cd5b93b14bd53))
* **zb:** populate program payout band, scope caps and finding flags ([6299750](https://github.com/FAZuH/ZuBug/commit/62997506f1c7e903293fa9a5efafc0680fe9ab79))
* **zb:** port CLI to Rust ([009e67c](https://github.com/FAZuH/ZuBug/commit/009e67ca00007a252dbb94cd81516dc5416ea562))
* **zb:** port payout-band populate and JSON robustness from main ([237c5b5](https://github.com/FAZuH/ZuBug/commit/237c5b5c13b1b20770fc0f089ed61be287570151)), closes [#24](https://github.com/FAZuH/ZuBug/issues/24)
* **zb:** port the PoC video engines into video subcommands ([9d9a72b](https://github.com/FAZuH/ZuBug/commit/9d9a72b0bbe14738f58e398c43dd1695c55e5c00))
* **zb:** resolve Bugcrowd token from env or token file, add tear property passes ([4310337](https://github.com/FAZuH/ZuBug/commit/431033745d91704b36295250ebc4eab0ca7f25b8))
* **zb:** resolve findings to bounty prices with a shared scope matcher ([feed46d](https://github.com/FAZuH/ZuBug/commit/feed46d353627cc2d1e2e0ca222c1205d61ffd4e))
* **zb:** score CVSS 4.0 severity vectors ([436fee5](https://github.com/FAZuH/ZuBug/commit/436fee58adb39e895cdb70d8afbc557c97114580))
* **zb:** serve web UI and API from zb serve with password auth ([81acc1a](https://github.com/FAZuH/ZuBug/commit/81acc1a917868c60cb872c3c9956bf02ab59a2ad)), closes [#199](https://github.com/FAZuH/ZuBug/issues/199) [#200](https://github.com/FAZuH/ZuBug/issues/200) [#192](https://github.com/FAZuH/ZuBug/issues/192)
* **zb:** versioned protocol handshake between clients and server ([3ff5aee](https://github.com/FAZuH/ZuBug/commit/3ff5aeefbd1ef79eea02840701a3e8a5fc956865)), closes [#208](https://github.com/FAZuH/ZuBug/issues/208)
* **zb:** zb-managed git endpoint for finding repos ([da5f311](https://github.com/FAZuH/ZuBug/commit/da5f31153bbf0575ab43e46094687c3e5a7da1e5))


### Bug Fixes

* add build.yml stub so the release workflow can start ([90be6a6](https://github.com/FAZuH/ZuBug/commit/90be6a6779fe8cf487187de72728e90a217f56b8)), closes [#218](https://github.com/FAZuH/ZuBug/issues/218)
* bound tesseract threads, resume OCR scans and add --scale ([f0bd468](https://github.com/FAZuH/ZuBug/commit/f0bd468d9f3e97f6ed5ec723a192b15baf3e5728))
* **bugcrowd:** clean scope target names and warn on brief-only scope ([8f2abc3](https://github.com/FAZuH/ZuBug/commit/8f2abc34c14da73123b381ed8586e57eb6db5952))
* **configs:** deny hunter writes to generated stage views ([fde9398](https://github.com/FAZuH/ZuBug/commit/fde9398e7a07c50d50b3126e04fc3341461c48a2))
* **configs:** pre-approve read-only tools for non-interactive lanes ([abe89a0](https://github.com/FAZuH/ZuBug/commit/abe89a04cc89fb215325ae754cb7f600810001a6))
* **configs:** remove vestigial poc/drafter grants for generated views ([11e08d3](https://github.com/FAZuH/ZuBug/commit/11e08d37993a8f7e75e441a41d3d5a32ab502c9e)), closes [#53](https://github.com/FAZuH/ZuBug/issues/53)
* declutter workflow diagram rows and duplicate dialog text ([bebc145](https://github.com/FAZuH/ZuBug/commit/bebc145e611fbc8f5a27f8933e6df4c9aa47616d))
* **discord-notify:** scaffold the secrets dir and fail loudly ([98fc47f](https://github.com/FAZuH/ZuBug/commit/98fc47f27b2be5ee0485443c1c6a93e37c3dec22))
* harden UI layout against worst-case data values ([7fdcb8b](https://github.com/FAZuH/ZuBug/commit/7fdcb8bc1d8b537272fd8d2456db9b4038cd04eb))
* **import:** --update refuses to clobber newer local writes ([009afa2](https://github.com/FAZuH/ZuBug/commit/009afa2f679fb825c748d3422add0d4c61601c12))
* register zb MCP in project config only ([03ef28d](https://github.com/FAZuH/ZuBug/commit/03ef28df1ffccba8e63b2f76dca9ba6570a9e4dd))
* remove sidebar expiring-soonest block ([c4bc4ae](https://github.com/FAZuH/ZuBug/commit/c4bc4ae0f0de49b1309033302ef72ee14b4bc31a))
* shorten severity badges to bucket and score, explain Working count ([3ad547a](https://github.com/FAZuH/ZuBug/commit/3ad547af7581db1015b3ef9bb63915b4e7115222))
* transactional install.sh ([3cb384d](https://github.com/FAZuH/ZuBug/commit/3cb384d827dcc47744df97c54c4dd947f0454149))
* **verify-zb:** update tool and leaf count pins ([8c235db](https://github.com/FAZuH/ZuBug/commit/8c235dbb437989f1d9ee0c6417a06f1f8c31e6ff)), closes [#195](https://github.com/FAZuH/ZuBug/issues/195)
* **web:** remove Platform/Handle column from Programs list ([4615bd2](https://github.com/FAZuH/ZuBug/commit/4615bd2dcfb7e5bc0792c34d9cfb058df663f130))
* **web:** remove Working explainer now that working state is deterministic ([9f9c9d1](https://github.com/FAZuH/ZuBug/commit/9f9c9d1d2eb200afb04acb46b5d63986d4e6fd2e))
* **zb:** accept --reason for any program set ([d35d5d2](https://github.com/FAZuH/ZuBug/commit/d35d5d2ac4105af579755f19f92ad1b7d74c4586))
* **zb:** address the lane follow-ups from the [#104](https://github.com/FAZuH/ZuBug/issues/104) review ([1e82574](https://github.com/FAZuH/ZuBug/commit/1e825745335ddf9bb08de676ea44e3b10e8bae1a))
* **zb:** address the query surface follow-ups from the [#98](https://github.com/FAZuH/ZuBug/issues/98) review ([0607175](https://github.com/FAZuH/ZuBug/commit/0607175fcf8d6cedb2888c29de38bb5431dd43c0))
* **zb:** align the notify gate with the workflow and add --sent ([2be5564](https://github.com/FAZuH/ZuBug/commit/2be5564f83f48607686ac8388ed7a4a1b29e9251))
* **zb:** always delimit surfaced stderr in mcp results ([333c62f](https://github.com/FAZuH/ZuBug/commit/333c62f2eb9bdf4c82ad3bff79fb7c1d8f87f77f)), closes [#12](https://github.com/FAZuH/ZuBug/issues/12)
* **zb:** cap secret scan depth ([52a82c5](https://github.com/FAZuH/ZuBug/commit/52a82c51def5ff963a9ad4ed8ebdae13115b047d))
* **zb:** close the stale-lock TOCTOU and make the httpd tear sweep deterministic ([da7e177](https://github.com/FAZuH/ZuBug/commit/da7e177b5642f6c06a2834c241bcd0e3ad534f83))
* **zb:** correct mcp annotations and surface success stderr ([a97c748](https://github.com/FAZuH/ZuBug/commit/a97c748d46cbce3f37f07d92298e7d8fbc7c741a)), closes [#12](https://github.com/FAZuH/ZuBug/issues/12)
* **zb:** count a shared non-target inode once in gc ([88468f6](https://github.com/FAZuH/ZuBug/commit/88468f60f4343687e052fe23f0e5d483c05e9827))
* **zb:** derive lane working state from recorded claim activity ([839480b](https://github.com/FAZuH/ZuBug/commit/839480b4d018cf33a1153f08d6cd8459606cb22b)), closes [#180](https://github.com/FAZuH/ZuBug/issues/180)
* **zb:** doctor reports non-UTF-8 JSON instead of crashing ([135b51d](https://github.com/FAZuH/ZuBug/commit/135b51dfd2e0e496d05a1347610bd844cf4d3a6f))
* **zb:** evidence scan tolerates deeply nested JSON ([12c83eb](https://github.com/FAZuH/ZuBug/commit/12c83ebb857f76e8bde377d0d7b15381f6d84774))
* **zb:** exit quietly on a broken stdout/stderr pipe ([c88bde2](https://github.com/FAZuH/ZuBug/commit/c88bde227abd5c665f1b750277d429b9935e331d))
* **zb:** gc plan reports only bytes dedup would reclaim ([dede507](https://github.com/FAZuH/ZuBug/commit/dede507a80b82b2c7493bec6ea6f6e1eabc9fd5a))
* **zb:** hunt add strips an existing date prefix from the slug ([3061773](https://github.com/FAZuH/ZuBug/commit/30617732d745188ade16e85d3f308599069546af))
* **zb:** make lane fencing errors diagnosable ([f6471db](https://github.com/FAZuH/ZuBug/commit/f6471db70aea7985bc982b8847f0b808b90d3fc6)), closes [#194](https://github.com/FAZuH/ZuBug/issues/194)
* **zb:** map Bugcrowd p5 bands into low slot when p4 absent ([e2b58d1](https://github.com/FAZuH/ZuBug/commit/e2b58d141a277d0880c51a3eedd2008ad27f4d25))
* **zb:** pin mcp tool table to the CLI leaf registry ([c6310dc](https://github.com/FAZuH/ZuBug/commit/c6310dc7b59776764c84368092d6a2481494abe2)), closes [#12](https://github.com/FAZuH/ZuBug/issues/12)
* **zb:** policy show returns the policy body over MCP ([ef8538a](https://github.com/FAZuH/ZuBug/commit/ef8538a33b5734a25c592fb8d76c09629d7b9dbf))
* **zb:** preserve JSON number lexemes ([7126dde](https://github.com/FAZuH/ZuBug/commit/7126dde67a0f4fc7be3e49fb2bf5c1a3f6718c01))
* **zb:** read nested program_max_cents in Bugcrowd brief aggregate, document token contract ([4fa4524](https://github.com/FAZuH/ZuBug/commit/4fa4524eef4f336f3afb4315f54ff2664eb02c13))
* **zb:** read_json reports deeply nested JSON instead of recursing ([f01ec37](https://github.com/FAZuH/ZuBug/commit/f01ec37a945f66658d76505a036150c42a7a6504))
* **zb:** record band-less payout on fetch/import, exempt ineligible from policy warning ([ca9528f](https://github.com/FAZuH/ZuBug/commit/ca9528f30ce28d0104f8a676a5df92e01e1475e3))
* **zb:** reject invalid mcp ids and argv-token injection ([e55867c](https://github.com/FAZuH/ZuBug/commit/e55867cce8a579462751a689e4e78aa9f83576e3)), closes [#12](https://github.com/FAZuH/ZuBug/issues/12)
* **zb:** serialize MCP token resets; add tear pass 2-3 route/session/race tests ([d218ad9](https://github.com/FAZuH/ZuBug/commit/d218ad9fd5568868af4ad56126d0637325812f37))
* **zb:** validate records before mutation ([22a7236](https://github.com/FAZuH/ZuBug/commit/22a7236a160e7888c2cc00e8e5bb8bbea72ea8ab))

