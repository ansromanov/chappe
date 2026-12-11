# Changelog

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
