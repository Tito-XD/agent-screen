# 图标来源

本机 App 图标直接使用 macOS `sips` 从已安装 App 的 ICNS 转换；Codex 使用应用内现成 PNG。最长边为 256 像素，保留透明通道。CLI 图标另见下表，采用原始 SVG 光栅化，没有生成式重画。图标和商标权利属于对应权利人。

代表色从 PNG 的实际像素选择：仅统计 alpha ≥ 200 的像素；彩色候选需 HSV 饱和度 ≥ 0.22、亮度最大通道 ≥ 70 且通道差 ≥ 28。选择最大 RGB 16 级色块内出现最多的原始颜色。当彩色像素不足 1% 时记录为灰阶图标，使用图内真实中性灰，不指定虚构品牌色。

| ID | PNG | 代表色 | 类型 | 原始资产路径 |
| --- | --- | --- | --- | --- |
| `workbuddy` | [workbuddy.png](workbuddy.png) | `#0DC8A6` | 彩色 | `/Applications/WorkBuddy.app/Contents/Resources/icon.icns` |
| `grok` | [grok.png](grok.png) | `#313131` | 灰阶，无可靠彩色主色 | `/Applications/Grok Bot.app/Contents/Resources/icon.icns` |
| `zcode` | [zcode.png](zcode.png) | `#4E4E4E` | 灰阶，无可靠彩色主色 | `/Applications/ZCode.app/Contents/Resources/icon.icns` |
| `cursor` | [cursor.png](cursor.png) | `#72716D` | 灰阶，无可靠彩色主色 | `/Applications/Cursor.app/Contents/Resources/Cursor.icns` |
| `zed` | [zed.png](zed.png) | `#232323` | 灰阶，无可靠彩色主色 | `/Applications/Zed.app/Contents/Resources/Zed.icns` |
| `nowledge` | [nowledge.png](nowledge.png) | `#92BCF4` | 彩色 | `/Applications/Nowledge Mem.app/Contents/Resources/icon.icns` |
| `opencode` | [opencode.png](opencode.png) | `#323232` | 灰阶，无可靠彩色主色 | `/Applications/OpenCode.app/Contents/Resources/icon.icns` |
| `mimo` | [mimo.png](mimo.png) | `#262626` | 灰阶，无可靠彩色主色 | `/Applications/Xiaomi MiMo.app/Contents/Resources/icon.icns` |
| `codex` | [codex.png](codex.png) | `#978FF8` | 原始 PNG 坐标 `(420,365)` 的实际像素 | `/Applications/ChatGPT.app/Contents/Resources/icon-codex-light.png` |

Codex 已使用 Codex 专用浅色图标；`electron.icns` 是旧 ChatGPT 标志，不使用。

## CLI 图标

原始 SVG 一并保留在本目录，PNG 由 macOS Quick Look (`qlmanage -t -s 256`) 光栅化，含 Quick Look 默认的不透明浅色背景；需要透明背景时应直接使用本目录原始 SVG 或另行转换。此次不安装额外软件，不重画。前三项复用先前下载的 Glance 网站公开 SVG；后两项直接取 Lobe Icons 发布包。

| ID | PNG / SVG | 来源 |
| --- | --- | --- |
| `claude` | [PNG](claude.png) / [SVG](claude.svg) | https://glance.hnew.city/assets/claude-vJdh_wNF.svg |
| `gemini` | [PNG](gemini.png) / [SVG](gemini.svg) | https://glance.hnew.city/assets/gemini-DSBX7Gau.svg |
| `copilot` | [PNG](copilot.png) / [SVG](copilot.svg) | https://glance.hnew.city/assets/copilot-C9GEQNVa.svg |
| `kimi` | [PNG](kimi.png) / [SVG](kimi.svg) | https://unpkg.com/@lobehub/icons-static-svg@latest/icons/kimi-color.svg |
| `antigravity` | [PNG](antigravity.png) / [SVG](antigravity.svg) | https://unpkg.com/@lobehub/icons-static-svg@latest/icons/antigravity-color.svg |

Lobe Icons 官方仓库采用 [MIT License](https://github.com/lobehub/lobe-icons/blob/master/LICENSE)，完整文本见 [LICENSE-LobeIcons.txt](LICENSE-LobeIcons.txt)。Glance 网站转载 SVG 的独立许可声明未在文件中提供；保留其实际下载来源，不据此宣称 Glance 网站整体采用 MIT。品牌商标权不因图标库许可转移。

提取日期：2026-11-06。

CLI PNG 已修正：临时 SVG 的根 width/height 明确设为 256，保留 viewBox；光栅化后按非白内容等比放大至最长边 232px 并居中于 256px 画布。原始 SVG 文件未修改。
