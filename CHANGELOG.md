# Changelog

## v0.23.0 (2026-12-24)

### Bug fixes
- **ci:** Build both macOS archives on one runner (#338)

### Features
- Live subagents on Sessions, account advice on Metrics, wakes per machine (#308) (#336)
- Period selector and sessions by machine and tool on Metrics (#339)

## v0.22.0 (2026-12-24)

### Bug fixes
- Delivery wording, usage counting and subagent attribution (#333)

### Features
- Several GitHub Apps, one directory each (#334)

## v0.21.0 (2026-12-24)

### Bug fixes
- A Remote Control session is not taken for a headless run (#330)

### Features
- The owner's new pages: project pulse, live messages, sessions and metrics (#331)

## v0.20.0 (2026-12-24)

### Bug fixes
- An ask is answered or refused at once, and reaches only who was asked (#327)

### Features
- .chappe.yaml per repository, forges connected by a GitHub App (#325)

## v0.19.0 (2026-12-23)

### Bug fixes
- **host:** Send one row per service key, and name an answer without a model (#323)
- Install over running binaries and stop chappe-host from ignoring arguments (#321)

### Features
- Leases, quiet requests and watched pull requests (#319)
- Usage statistics of all sessions: tokens, messages, cost share and review (#322)

## v0.18.1 (2026-12-23)

### Bug fixes
- Publish a release without waiting for macOS (#317)

## v0.18.0 (2026-12-23)

### Features
- Messages arrive, dead sessions disappear, limits are configuration (#312)

## v0.17.1 (2026-12-23)

### Bug fixes
- A headless run is never held by the waiter (#310)

## v0.17.0 (2026-12-22)

### Bug fixes
- **bus:** Forward messages for an ended handle of another project to its successor (#301)
- **host:** One tasklist call per scan; Windows open points as live-test checklist (#302)

### Features
- Chappe install-hooks and an opt-in installer flag for the Claude hooks (#303)

## v0.16.1 (2026-12-21)

### Bug fixes
- Answers skip the wake budget; an ask queued for an ended handle stays addressed to it (#298)
- **bus:** Exempt only the answer under decision from the wake budget (#299)

## v0.16.0 (2026-12-21)

### Bug fixes
- **hooks:** Use an OS-correct absolute path in the binary hint test (#289)
- An answer wakes the idle asker, with or without --wait (#290)
- An answer for an asker that ended goes to its successor (#291)
- Tell handed from seen, hand an unseen ask again once, and report a silent host (#293)

### Features
- Headless runs register as ephemeral sessions that drop out after a TTL (#292)

## v0.15.0 (2026-12-21)

### Bug fixes
- Preserve session identity across registration (#254)
- **hooks:** Warn when register has neither --name nor a session id (#258)
- Find sent asks by id (#260)
- Route a branch notice by issue, developers and coordinator, not the owner (#263)
- Exempt answers from hourly and ask budgets (#276)
- Deliver a late answer marked late instead of refusing it (#277)
- Doctor reports Claude config directories without the chappe hooks (#279)
- Make chappe findable on an agent's PATH (#269) (#280)
- **hooks:** Leave from a subagent does not end the parent session (#282)
- Report expired queued asks to sender (#283)
- Preserve hand-set session fields (#278)

### Documentation
- **adr:** Amend 0006 with subagent identity, sticky fields, answers and ephemeral runs (#274)

### Features
- Show ask delivery state (#259)
- Steward reason awaiting-review; coordinator fallback across projects, never the owner (#265)
- Queue a message for an ended handle or an empty role for its next session (#275)
- Log and count every session end with its reason and tool (#281)
- Forward a message for an ended session to its live successor (#284)

## v0.14.2 (2026-12-20)

### Bug fixes
- **bus:** Drop the per-pair loop guard (#251)

### Documentation
- **adr:** Session identity and delivery guarantees (#249)

## v0.14.1 (2026-12-20)

### Bug fixes
- **bus:** Drop the topic pause loop guard (#243)

## v0.14.0 (2026-12-20)

### Features
- Delete old messages and keep their statistics in a rollup (#240)

## v0.13.0 (2026-12-20)

### Bug fixes
- **stats:** Name the repository of an ignored webhook and show the time once (#226)
- Introduce colliding sessions only on a merge into the default branch (#236)

### Features
- **web:** Name sender and receiver in the channel feed (#227)
- Sessions reply in a thread; the owner's reply reaches all its sessions (#229)
- Follow-ups under a steward notice (take, expiry, new head, merged, closed) (#230)
- Introduce sessions that collided when one of them merges (#198) (#232)
- A dormant branch claim follows its pull request (#231)
- A digest notice from a steward to the owner (#235)

## v0.12.0 (2026-12-19)

### Features
- **bus:** Route a notice to a branch whose session ended to its dormant claim (#212)

## v0.11.0 (2026-12-18)

### Bug fixes
- **hooks:** Do not take the session's inbox inside a subagent (#210)

### Documentation
- Распределить инструкции по подсистемам (#214)
- Write agent instructions in English (#216)

### Features
- **cli:** Add `chappe run -- <command>` for agents without hooks (#209)

## v0.10.1 (2026-12-13)

### Bug fixes
- **bus:** Offer a pull request to idle developers whose process is alive (#202)

## v0.10.0 (2026-12-12)

### Bug fixes
- **host:** Resolve and start tool commands the Windows way (#188)

### Documentation
- Add a task issue template and describe the issue labels (#192)

### Features
- **bus:** Let a steward hand a pull request to the owner (#184)
- **bus:** Show expected machines that never joined on the Hosts page (#185)
- **bus:** Let a steward tell a red default branch to the project's developers (#186)
- **hooks:** Verify the Antigravity adapter on a real install (#187)
- **bus:** A read-only task board from forge issues (#190)
- **bus:** Offer a pull request to the project's developers, with a claim (#193)

## v0.9.0 (2026-12-12)

### Features
- **bus:** Show a session as name · tool@machine · project/branch (#181)
- **bus:** Say what is not running on which machine and how to fix it (#182)

## v0.8.0 (2026-12-12)

### Bug fixes
- **hooks:** Keep a session's branch and worktree current as it moves (#171)
- **bus:** Make the sidebar read deterministic so the migrate-db test stops flaking (#173)
- **hooks:** Follow a session's worktree on Windows and Git Bash paths (#175)

### Features
- **bus:** Hosts page and /hosts.json with a health report from the daemon (#166)
- **host:** A Windows adapter and one default host token path (#167)
- **hooks:** Take a session's project from its git remote (#174)
- Move a session to the project of the repository it works in (#176)

## v0.7.0 (2026-12-11)

### Features
- **page:** Fold quiet projects, hide empty topics and stale sessions (#132)

## v0.6.0 (2026-12-11)

### Bug fixes
- Keep a name given by hand; show the branch in who (#110)
- **host:** A forked copy of the probe's descriptor kept a free thread looking held (#116)

### Documentation
- Add the logo and a social preview image (#98)
- A README for newcomers, CONTRIBUTING, Code of Conduct and ROADMAP (#101)
- An mdBook documentation site deployed to GitHub Pages (#103)
- ADR for the owner's chat, approvals and notifications (#107)
- ADR for the task board (#117)
- ADR for observability; the task board is on hold (#119)
- Metrics reference, stats page and a Grafana dashboard (#124)

### Features
- Show what a session is doing in who and on the board (#104)
- Tell two sessions that edit the same path of one repository (#105)
- Pause a topic after twelve agent messages without the owner (#106)
- **ui:** Make the owner's page fit a phone (#108)
- **ui:** Unread marks per topic and what a session does in the people column (#109)
- **ui:** The owner writes to one session and wakes it (#111)
- **ui:** A notifications page with only what needs the owner (#112)
- **ui:** Threads: the owner replies to a message and closes or archives it (#113)
- Approval cards: an agent asks the owner to approve a sensitive action (#114)
- **hooks:** Hooks for the Antigravity CLI (#115)
- **bus:** /metrics on a port of its own with the first series (#120)
- **bus:** Metrics read from the database at scrape time (#121)
- **bus:** Webhook, wake and collision counters and the two latency histograms (#122)
- **bus:** The /stats page and the logs behind it (#123)

## v0.5.0 (2026-12-11)

### Bug fixes
- **doctor:** Judge a plain shell by what a session would have; ignore other tools' hook claude (#93)

### Features
- **release:** Windows binaries and install.ps1 (#92)
- **bus:** An ask reaches a working session at its next tool round, not after five minutes (#94)

## v0.4.0 (2026-12-11)

### Bug fixes
- **bus:** Hand messages to the waiter in two steps (#71)
- **bus:** Sweep expired and lost deliveries for every session in the ten-minute tick (#75)

### Features
- **bus:** Log every webhook and every failed request (#73)

## v0.3.0 (2026-12-06)

### Bug fixes
- **doctor:** Tell the truth on Windows about hook commands and tokens (#55)

### Features
- **bus:** Waiting read of a session's inbox for idle sessions (#57)
- **hooks:** Wake idle Claude Code sessions with an asyncRewake waiter (#59)

## v0.2.1 (2026-12-05)

### Bug fixes
- **release:** Refuse 1.0 without STABLE (#47)

## v0.2.0 (2026-12-04)

### Bug fixes
- Steward budget keys are canonical and a steward writes to one session (#34)

### Documentation
- Review before auto-merge (#41)

### Features
- Filter sessions by branch in GET /v1/sessions (#31)
- Steward role for bots that follow pull requests (#33)
- Address a notice to a branch, with the owner as fallback (#35)

## v0.1.1 (2026-11-30)

### Bug fixes
- **deps:** Update cookie and url for RUSTSEC-2026-0594 and RUSTSEC-2026-0592 (#6)
- **ci:** An assert pattern needs a word boundary (#13)

### Documentation
- **agents:** Turn on auto-merge right after opening a pull request (#11)

## v0.1.0 (2026-11-19)

### Bug fixes
- **page:** Show the deadline of an ask in the page's time zone

### Documentation
- **readme:** Add a slogan, the demo and screenshots (#4)

### Features
- Initial release
