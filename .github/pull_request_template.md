## What changed and why


## Checklist
- [ ] Ponytail review of the diff (`/ponytail-review`), its findings fixed or answered here
- [ ] `npm test` passes
- [ ] `npm run e2e` passes (its shards run at once; beside another run give it its own `PF_PORT_OFFSET=<n>`, e.g. 2000 + n × 100), or say why it wasn't run
- [ ] Added a `changes/<branch>.md` fragment in plain words for friends (a few `- ` lines, optionally under a first line `New:`, `Better:` or `Fixed:`; none if friends won't notice the change); never mention Beth. CHANGELOG.md untouched: the release writes it from the fragments
- [ ] No Beth in docs: the easter egg stays out of CHANGELOG.md, the README and other user docs
