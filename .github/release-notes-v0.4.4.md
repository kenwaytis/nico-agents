## Nico Agents v0.4.4 — Web Search & Web Fetch

- **Search the web and read public pages.** Nico can use native `web_search`
  for current information and `web_fetch` for Markdown from a URL. Both call
  the standalone DeepSeek APIs, with either an OpenAI or DeepSeek model.
  Dreaming does not get these tools. No browser, local fetch or cache is added.
- **Reuse your DeepSeek key.** Existing DeepSeek keys enable Web Tools by
  default. With an OpenAI model, add a key separately in `nico setup` or with
  `nico auth deepseek`. Turn the tools off with
  `nico config set web.enabled false`. `nico status` and `nico doctor` show
  the local configuration without sending a Web request.
- **Billing and privacy.** Under the [DeepSeek pricing](https://api-docs.deepseek.com/guides/search/#billing),
  Search and Fetch each cost CNY 5 per 1,000 successful requests with results,
  separately from model tokens. DeepSeek receives the query or URL; bounded
  results become part of the normal session and model context. Don't send
  private material or secret URLs. Existing core documents are not overwritten.

### Upgrade

From v0.4.3, run `nico update` (or `nico update --yes` for automation). Saved
`[update]` API and download/mirror settings carry over. From v0.4.1/v0.4.2 on a
restricted network, see the [one-time mirror migration](https://github.com/kenwaytis/nico-agents/blob/v0.4.4/README.md#release-sources-on-restricted-networks).

Each release archive contains the single `nico` binary for its platform.
Check agent downloads against `SHA256SUMS`; both `install.sh` and `nico update`
do this automatically.

[English](https://github.com/kenwaytis/nico-agents/blob/v0.4.4/README.md#web-tools) · [简体中文](https://github.com/kenwaytis/nico-agents/blob/v0.4.4/README.zh-CN.md#联网工具) · [繁體中文](https://github.com/kenwaytis/nico-agents/blob/v0.4.4/README.zh-TW.md#網路工具) · [日本語](https://github.com/kenwaytis/nico-agents/blob/v0.4.4/README.ja.md#ウェブツール)
