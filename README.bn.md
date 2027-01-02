<!-- এই ফাইলটি README.md-এর বাংলা অনুবাদ। ইংরেজি README-তে পরিবর্তন হলে এই ফাইলটিও হালনাগাদ করুন। -->

<p align="center">
  <a href="https://getartcraft.com/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/brand/artcraft-logo-white.svg">
      <img alt="ArtCraft" src="docs/brand/artcraft-logo.svg" width="200">
    </picture>
  </a>
</p>

<p align="center">
  <img src="assets/app-icon/hicolor/256x256/apps/ai.storyteller.craft-anything.png" width="128" height="128" alt="Craft Anything-এর আইকন: নীল টাইলের ওপর খোদাই করা একটি দাঁড়কাক">
</p>

<h1 align="center">Craft Anything</h1>

<p align="center">
  <a href="README.md">English</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh.md">简体中文</a> · <a href="README.zh-hant.md">繁體中文</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.it.md">Italiano</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.pt.md">Português</a> · <a href="README.th.md">ไทย</a> · <a href="README.tr.md">Türkçe</a> · <b>বাংলা</b>
</p>

<p align="center">
  <b>যেকোনো ওয়েবসাইট, অ্যাপ বা গেম কীভাবে কাজ করে দেখুন, তারপর AI-কে দিয়ে নিজের সংস্করণ তৈরি করান; প্রমাণনির্ভর, বিশুদ্ধ Rust-এ লেখা একটি ওপেন-সোর্স ক্লিন-রুম ইঞ্জিন।</b><br>
  কোনো লক্ষ্য দেখিয়ে কী চান তা বলুন, আর এটি প্রকৃত পরিদর্শন সরঞ্জাম দিয়ে মূল জিনিসটি বিশ্লেষণ করবে,<br>
  একটি কোডিং এজেন্টকে নতুন প্রজেক্ট বানাতে দেবে, মূলটির সঙ্গে ফলাফল মিলিয়ে দেখবে এবং প্রয়োজনমতো পরিমার্জন করবে।
</p>

<p align="center">
  <img alt="১০০% Rust" src="https://img.shields.io/badge/100%25-Rust-b7410e?style=flat-square&logo=rust">
  <img alt="macOS · Windows · Linux · FreeBSD · Web" src="https://img.shields.io/badge/macOS%20%C2%B7%20Windows%20%C2%B7%20Linux%20%C2%B7%20FreeBSD%20%C2%B7%20Web-native-2d81ff?style=flat-square">
  <img alt="লাইসেন্স: MIT OR Apache-2.0" src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-3a3a3a?style=flat-square">
  <img alt="অবস্থা: প্রাথমিক আলফা" src="https://img.shields.io/badge/status-early%20alpha-d69e2e?style=flat-square">
  <br>
  <a href="https://sonarcloud.io/project/overview?id=storytold_craft-anything"><img alt="SonarCloud দিয়ে স্ক্যান করা হয়েছে" src="https://img.shields.io/badge/Scanned_by-SonarCloud-4b9fd5?style=flat-square&logo=sonarqubecloud&logoColor=white"></a>
  <a href="https://coderabbit.ai"><img alt="CodeRabbit দিয়ে পর্যালোচনা করা হয়েছে" src="https://img.shields.io/coderabbit/prs/github/storytold/craft-anything?style=flat-square&label=Reviewed%20by%20CodeRabbit&logo=coderabbit"></a>
</p>

<p align="center">
  <a href="https://discord.gg/artcraft"><img alt="Discord-এ ArtCraft কমিউনিটিতে যোগ দিন" src="https://img.shields.io/badge/Join%20us%20on%20Discord-5865F2?style=for-the-badge&logo=discord&logoColor=white" height="40"></a>
</p>

<p align="center">
  <a href="#downloads"><b>Craft Anything ডাউনলোড করুন</b></a> ·
  <a href="https://getartcraft.com/">ArtCraft</a> ·
  <a href="https://getartcraft.com/apps">সব Crafting অ্যাপ</a>
</p>

<br>

<p align="center">
  <img src="docs/images/project-website.png" alt="Craft Anything-এ একটি ওয়েবসাইট প্রজেক্ট: চেকলিস্টে কোন বিষয়গুলো মেলেনি এবং প্রতিটি পৃষ্ঠা কতটা মিলেছে তা দেখা যায়, বিল্ডার জানায় তার সংস্করণ প্রস্তুত, কমান্ড চালানোর আগে একটি অনুমোদন কার্ড জিজ্ঞেস করে এবং পরিকল্পনায় চারটির মধ্যে দুটি ধাপ সম্পন্ন দেখায়" width="100%">
  <br>
  <sub>একটি ওয়েবসাইট প্রজেক্ট: প্রতিটি পরীক্ষায় বিল্ডটি কতটা মিলে তা দেখায়, নিয়মের বাইরে কিছু হলে আপনি অনুমোদন দেন, আর পরিকল্পনায় বাকি কাজ দেখা যায়।</sub>
</p>

> [!NOTE]
> **ArtCraft সব ধরনের শিল্পীর কমিউনিটি।** চিত্রশিল্পী, ফটোগ্রাফার,
> চলচ্চিত্র নির্মাতা, ইলাস্ট্রেটর, ডিজাইনার, অ্যানিমেটর, শখের সৃষ্টিশীল মানুষ,
> এমনকি যিনি গত সপ্তাহে প্রথম পেন্সিল ধরেছেন তিনিও। আপনি কিছু তৈরি করলেই আমাদের একজন। **[Discord-এ এসে কথা বলুন](https://discord.gg/artcraft)।**

<p align="center">
  <a href="#how-it-works">যেভাবে কাজ করে</a> ·
  <a href="#two-ways-to-use-it">ব্যবহারের দুটি উপায়</a> ·
  <a href="#ai">AI</a> ·
  <a href="#built-for-agents">এজেন্টের জন্য তৈরি</a> ·
  <a href="#under-the-hood">ভেতরের প্রযুক্তি</a> ·
  <a href="#get-started">শুরু করুন</a> ·
  <a href="#status">অবস্থা</a> ·
  <a href="#downloads">ডাউনলোড</a> ·
  <a href="https://discord.gg/artcraft">Discord</a>
</p>

<br>

<table>
  <tr>
    <td width="25%" valign="top">
      <h3>🔍 যেকোনো কিছু বিশ্লেষণ করুন</h3>
      ওয়েবসাইট, ডেস্কটপ অ্যাপ, ফোনের অ্যাপ, গেম ও ফাইল: প্রকৃত পরিদর্শন সরঞ্জাম দিয়ে জানা যায় এগুলো কীভাবে তৈরি এবং কী কাজ করে, আর প্রতিটি উত্তরের পেছনে থাকে প্রমাণ।
    </td>
    <td width="25%" valign="top">
      <h3>🛠️ নিজেরটি তৈরি করুন</h3>
      কী চান বলুন ("এই ওয়েবসাইটটি আবার তৈরি করো", "Rust-এ এই গেমের খেলার ধরনটি তৈরি করো"), আর একটি কোডিং এজেন্ট আপনার চাওয়া প্রযুক্তি ব্যবহার করে নতুন প্রজেক্ট তৈরি করবে।
    </td>
    <td width="25%" valign="top">
      <h3>✅ অনুমান নয়, যাচাই করা</h3>
      প্রতিটি বিল্ড মূলটির সঙ্গে তুলনা করা হয় (তিনটি স্ক্রিন-প্রস্থে পৃষ্ঠা, গেমের নিজস্ব স্ব-পরীক্ষা, অ্যাপের রান) এবং কাছাকাছি না হওয়া পর্যন্ত পরিমার্জন করা হয়।
    </td>
    <td width="25%" valign="top">
      <h3>🤖 এজেন্ট ব্যবহারের উপযোগী</h3>
      ৩২০টি টুল, প্রতিটিই একটি CLI কমান্ড এবং একটি MCP টুল—যাতে যেকোনো এজেন্ট অ্যাপের ব্যবহৃত একই ইঞ্জিন চালাতে পারে। পরিদর্শনে AI লাগে না।
    </td>
  </tr>
</table>

<br>

## <a id="how-it-works"></a>যেভাবে কাজ করে

Craft Anything-কে কোনো লক্ষ্য দেখান, কী চান বলুন, তারপর Start চাপুন। আপনার সিদ্ধান্ত দরকার হলে
সহজ ভাষায় জিজ্ঞেস করে এটি চারটি ধাপে কাজ করে:

1. **বিশ্লেষণ:** মূল জিনিসটি পরীক্ষা করে—প্রতিটি প্রস্থে পৃষ্ঠা, কোড, ফাইল এবং এটি কীভাবে চলে।
2. **তৈরি:** একটি কোডিং এজেন্ট আপনার অনুরোধে উল্লেখ করা ভাষা, ফ্রেমওয়ার্ক বা ইঞ্জিনে
   (অথবা যুক্তিসঙ্গত কোনো ডিফল্টে) নতুন প্রজেক্ট তৈরি করে।
3. **যাচাই:** বিল্ডটির সঙ্গে মূলটি তুলনা করে এবং কোন বিষয়গুলো এখনও মেলেনি তা জানায়।
4. **প্রস্তুত:** ফলাফল খুলুন, চালান বা প্রিভিউ দেখুন; অথবা পরিবর্তন চাইলে এটি আরও পরিমার্জন করবে।

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/make.png" alt="তৈরির স্ক্রিন: পুনর্নির্মাণের জন্য ওয়েবসাইট, অ্যাপ বা গেম বেছে নিন, ঠিকানা দিন, Clean room বা Deep নির্বাচন করুন, কী চান বলুন এবং Start চাপুন" width="100%"><br>
      <sub><b>তৈরি:</b> কী পুনর্নির্মাণ করবেন বেছে নিন, কী চান বলুন, Start চাপুন।</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/project-game.png" alt="একটি সম্পূর্ণ স্নেক গেম প্রজেক্ট, সব ধাপ শেষ এবং গেম খেলার বোতাম আছে" width="100%"><br>
      <sub><b>প্রস্তুত:</b> গেম খেলুন, অথবা নিচে পরিবর্তন চাইতে পারেন।</sub>
    </td>
  </tr>
</table>

## <a id="two-ways-to-use-it"></a>ব্যবহারের দুটি উপায়

- **সহজ (ডিফল্ট):** "আপনি কী বানাতে চান?" ওয়েবসাইট, অ্যাপ বা গেম বেছে নিয়ে বর্ণনা দিন,
  তারপর Start চাপুন। প্রজেক্ট পৃষ্ঠায় চারটি ধাপ (বিশ্লেষণ → তৈরি → যাচাই → প্রস্তুত), এজেন্টের
  কাজের সহজ বর্ণনা, প্রশ্ন ও অনুমোদনের কার্ড, ফলাফল কতটা মিলেছে এবং ফলাফল বা তার ফোল্ডার
  খোলার বোতাম দেখা যায়। নিচের বক্সে পরিবর্তন চাইতে পারেন। "শুধু ভেতরটা দেখুন" Deep mode-এ
  কিছু না বানিয়েই কোনো লক্ষ্য সম্পর্কে প্রশ্ন করতে দেয়।
- **উন্নত:** সম্পূর্ণ ওয়ার্কবেঞ্চ: প্রতিটি টুল (Ctrl/Cmd+K), ফাংশন, স্ট্রিং, pseudo-C,
  disassembly, hex, call graph, প্রমাণ, অজানা বিষয়, কাজ, লগ এবং এজেন্ট কনসোল।

দুই মোডই একই ইঞ্জিন ব্যবহার করে।

## <a id="clean-room-or-deep"></a>Clean room নাকি Deep

- **Clean room (ডিফল্ট):** মূল জিনিসের ভেতরের কিছুই পড়া হয় না—কোড, ফাইল বা পৃষ্ঠার
  সোর্সও নয়। Craft Anything দৃশ্যমান তথ্য দিয়ে কাজ করে: আপনার যোগ করা ছবি, একজন ভিজিটর
  ওয়েবসাইটে যা দেখতে পান (স্ক্রিনশট, দৃশ্যমান লেখা, মাপা বিন্যাস, রং, ফন্ট ও ব্যবধান, খোলা
  মেনু) এবং অনুমতি দিলে অ্যাপের উইন্ডোর ছবি। ভেতরে দেখার চেষ্টা করে এমন টুল প্রত্যাখ্যান করা
  হয় এবং Deep mode চালু করার উপায় জানানো হয়।
- **Deep:** আপনার ব্যক্তিগত ব্যবহারের জন্য সব টুল ব্যবহার করা হয়। বিল্ট-ইন ইঞ্জিন (এবং
  ইনস্টল করা থাকলে Ghidra) দিয়ে প্রোগ্রামের কোড ও ফাইল পড়া হয়, ওয়েবসাইটের JavaScript পড়া
  হয় এবং শুরুর পৃষ্ঠা পর্যবেক্ষণ করা হয়; বিল্ডারও সব টুল ব্যবহার করতে পারে।

Clean room হলো Craft Anything কী করতে দেয় বা প্রত্যাখ্যান করে তার নিয়ম। এটি অপারেটিং সিস্টেমের
স্যান্ডবক্স নয়—আপনার কম্পিউটারকে বিচ্ছিন্ন করে না। আপনি যে কোডিং এজেন্ট চালান, সেটি আপনার
পরিচয়েই, অর্থাৎ অপারেটিং সিস্টেমে আপনার অ্যাকাউন্টের অনুমতি নিয়ে চলে; এটি কী পড়তে, লিখতে বা
চালাতে পারবে তা তার নিজস্ব অনুমতির ওপর নির্ভর করে। এজেন্টের নিজস্ব কোন টুল Craft Anything আটকাতে পারে তা এজেন্টভেদে আলাদা; Claude Code-এর
চ্যাট ও প্রশ্নের টুলের জন্য দেখুন [`docs/claude-code.md`](docs/claude-code.md)।

টাইটেল বার বা Settings-এ সুইচ করুন, `settings_set deep_mode true` ব্যবহার করুন, অথবা একবারের
CLI রান-এ `--deep` (বা `--clean-room`) দিন।

<p align="center">
  <img src="docs/images/workbench.png" alt="উন্নত ওয়ার্কবেঞ্চ: ফাংশনের তালিকা, নির্বাচিত ফাংশনের pseudo-C, টুল কলসহ এজেন্টের উত্তর এবং প্রমাণের খতিয়ান" width="100%">
  <br>
  <sub><b>উন্নত:</b> ফাংশন, pseudo-C, এজেন্ট এবং প্রতিটি উত্তরের পেছনের প্রমাণ।</sub>
</p>

## <a id="ai"></a>AI

বিল্ড করতে আপনার কম্পিউটারে একটি কোডিং এজেন্ট থাকতে হবে। প্রথমে **Claude Code** সমর্থিত:
Craft Anything আপনার নিজের, অপরিবর্তিত `claude` প্রোগ্রাম চালায়, যা আপনার নিজের সাইন-ইন
ব্যবহার করে; Craft Anything কখনো আপনার অ্যাকাউন্ট দেখে না বা পরিচালনা করে না। এর ব্যবহার
Anthropic-এর সঙ্গে আপনার নিজস্ব চুক্তির আওতায় পড়ে। কীভাবে এবং কেন, তা জানতে
[docs/claude-code.md](docs/claude-code.md) দেখুন। Codex-এর একটি অ্যাডাপ্টার আছে, তবে
বাস্তব ইনস্টলে এখনও যাচাই করা হয়নি। **GitHub Copilot**-এর জন্য ACP-এর মাধ্যমে ইনস্টল করা
Copilot CLI ব্যবহার করা যায়: আলাদাভাবে `copilot login` দিয়ে সাইন ইন করুন। **Grok Build**
ACP-এর মাধ্যমে আপনার ইনস্টল করা `grok` প্রোগ্রাম (`grok agent stdio`) ব্যবহার করতে পারে:
আলাদাভাবে `grok login` দিয়ে সাইন ইন করুন। [docs/grok.md](docs/grok.md) দেখুন।
**Kimi Code CLI** ACP-এর মাধ্যমে ইনস্টল করা `kimi` প্রোগ্রাম (`kimi acp`) ব্যবহার করতে পারে:
আলাদাভাবে `kimi login` দিয়ে সাইন ইন করুন; এটি এখনও সরাসরি চালিয়ে পরীক্ষা করা হয়নি। ACP-তে
কথা বলতে পারে এমন অন্যান্য এজেন্টও প্রতিটি ব্যাকএন্ডের জন্য বেছে নেওয়া যায় (Gemini CLI,
Qwen Code, opencode, goose, Hermes, Maki, Devin); এদের মধ্যে Maki এবং Devin সরাসরি চালিয়ে
পরীক্ষা করা হয়েছে (Devin ACP-তে ব্যাকএন্ডে সংরক্ষিত key দিয়ে প্রমাণীকরণ করে—এর নিজস্ব CLI
সাইন-ইন ACP-এর ক্ষেত্রে গণ্য নয়)। প্রশ্ন ও বিশ্লেষণের জন্য Anthropic, OpenAI, OpenRouter,
xAI ( `XAI_API_KEY` সেট থাকলে Grok) এবং স্থানীয় OpenAI-সামঞ্জস্যপূর্ণ সার্ভার পাওয়া যায়
(Settings → AI)।

## <a id="built-for-agents"></a>এজেন্টের জন্য তৈরি

প্রতিটি টুলই CLI সাবকমান্ড এবং MCP টুল—তাই অ্যাপ ছাড়াই কোনো এজেন্ট লক্ষ্য বিশ্লেষণ বা সম্পূর্ণ
পুনর্নির্মাণ করতে পারে:

```sh
craft-anything-cli commands                                   # প্রতিটি টুল, টুলসেট অনুযায়ী
craft-anything-cli mcp --automation-read-root ~/Projects --automation-write-root ~/Projects  # যেকোনো MCP ক্লায়েন্টে পরিবেশন করুন
craft-anything-cli rebuild https://example.com "Recreate this website"
```

ফলাফল হলো আত্মবিশ্বাস, কভারেজ এবং সীমাবদ্ধতাসহ প্রমাণ-রেকর্ড; বড় ফলাফল প্রথমে সারাংশ হিসেবে
ফেরত আসে, তারপর `core_evidence_browse` দিয়ে পৃষ্ঠা ধরে দেখা যায়।
`craft-anything-cli setup` দিয়ে Craft Anything-কে কোডিং-এজেন্ট অ্যাপের সঙ্গে যুক্ত করুন।

## <a id="under-the-hood"></a>ভেতরের প্রযুক্তি

দেশীয় প্রোগ্রাম, .NET, Java, Android, Apple, Electron/JavaScript, ওয়েবসাইট, ফার্মওয়্যার,
প্যাকেট ক্যাপচার, ডেটাবেস ও গেম ফাইলের জন্য বিশুদ্ধ Rust-এ তৈরি রিভার্স-ইঞ্জিনিয়ারিং ইঞ্জিন।
এটির নিজস্ব decoder, disassembler এবং decompiler বাইরের কোনো প্রোগ্রাম ছাড়াই কাজ করে; Deep
mode-এ সব টুল এবং ইনস্টল থাকলে Ghidra-ও ব্যবহার হয়। এটি ডেস্কটপ অ্যাপ (egui), CLI ও MCP
সার্ভার চালায়; এর কিছু অংশ WebAssembly হিসেবে ব্রাউজারেও চলে। সম্পূর্ণ তালিকা
[docs/tools.md](docs/tools.md)-এ।

## <a id="get-started"></a>শুরু করুন

Rust **1.97 বা নতুন** সংস্করণ লাগবে (একটি dependency-এর জন্য; `rustup update`)। Debian বা
Ubuntu-তে ডেস্কটপ অ্যাপের জন্য এগুলোও লাগবে:

```sh
sudo apt-get install build-essential libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libx11-dev libxrandr-dev libxi-dev libgl1-mesa-dev libgtk-3-dev
```

এরপর:

```sh
git clone https://github.com/storytold/craft-anything && cd craft-anything
cargo run --release -p craft-anything                # ডেস্কটপ অ্যাপ
cargo install --path apps/craft-anything-cli         # CLI, নাম `craft-anything-cli`
craft-anything-cli doctor                            # ইনস্টলেশন, কোডিং এজেন্ট ও ইঞ্জিন পরীক্ষা করে
```

বিল্ড করতে কম্পিউটারে সাইন-ইন করা একটি কোডিং এজেন্ট লাগবে ([AI](#ai) দেখুন); কী অনুপস্থিত তা
`doctor` জানায়। কমান্ড লাইন থেকে পুনর্নির্মাণ করুন (টার্মিনালে প্রশ্ন করা হবে):

```sh
craft-anything-cli rebuild https://example.com "Recreate this website"
craft-anything-cli rebuild - "A snake game in Rust" --rounds 1
craft-anything-cli rebuild https://example.com "Make the header blue" --continue-in "<project folder>"
craft-anything-cli rebuild - "Add a contact form" --project-folder "<your folder>" --existing edit
```

নতুন প্রজেক্ট `Documents/Craft Anything`-এ তৈরি হয় (Settings → General-এ বদলানো যায়)।
প্রতিটি প্রজেক্ট ফোল্ডারে থাকে `craft.json` (অনুরোধ, লক্ষ্য, অবস্থা ও ইতিহাস), `capture/`
(লক্ষ্য থেকে রেকর্ড করা তথ্য), `app/` (তৈরি করা প্রজেক্ট), `checks/` (মূলটির সঙ্গে প্রতিটি
তুলনা), `investigation.cany/` (প্রমাণ) এবং `inbox/` (খোলা প্রশ্ন)।

আপনার বেছে দেওয়া ফোল্ডারেও প্রজেক্ট শুরু করা যায় (Start-এর নিচে Choose a folder… অথবা
`--project-folder`)। সেখানে আগে থেকেই ফাইল থাকলে সেগুলোর ভূমিকা জানান: অ্যাপটি নিজেই, যেটি
বিল্ডার সরাসরি সম্পাদনা করবে; অথবা শুরু করার উপকরণ, যার পাশে `app/`-এ অ্যাপ তৈরি হবে
(Settings → General-এ উত্তরটি মনে রাখা যায়)। Settings → General-এ আরও ফোল্ডারের প্রজেক্টও
দেখা যায়; কোনোটি সরালে শুধু তালিকা থেকে বাদ যায়।

## <a id="status"></a>অবস্থা

> [!IMPORTANT]
> **অবস্থা:** Craft Anything এখনও প্রাথমিক আলফা পর্যায়ে। বর্তমানে কী কাজ করে, কী আংশিক এবং
> এরপর কী আসছে:
>
> - **এখন কাজ করে:** ডেস্কটপ অ্যাপ (সহজ ও উন্নত), CLI এবং MCP সার্ভার; Claude Code-কে বিল্ডার
>   হিসেবে ব্যবহার করে ওয়েবসাইট, অ্যাপ ও গেমের বিশ্লেষণ → তৈরি → যাচাই → প্রস্তুত কর্মপ্রবাহ;
>   তিনটি স্ক্রিন-প্রস্থে ওয়েবসাইট যাচাই; Unity, Unreal বা Godot-এ গেম পুনর্নির্মাণ; Ghidra-সহ
>   Deep mode; তৈরি করা ছবি ও 3D মডেল (ঐচ্ছিক, আপনার নিজস্ব fal.ai key); প্লাগইন (MCP সার্ভার
>   এবং `wasm-plugins` বিকল্পসহ বিল্ডে WASM component)।
> - **আংশিকভাবে আছে:** API key ও অন্যান্য কোডিং এজেন্ট দিয়ে বিল্ড (তৈরি, তবে সরাসরি চালানো
>   হয়নি), অ্যাপ ও গেমের আচরণ যাচাই, এবং কয়েকটি ইঞ্জিন টুল যা শুধু বিকল্প পরীক্ষামূলক
>   বাস্তবায়নের সঙ্গে যাচাই করা হয়েছে।
> - **প্রকাশিত:** Windows, macOS, Linux এবং FreeBSD-এর ইনস্টলারসহ সর্বসাধারণের জন্য রিলিজ
>   [Releases পৃষ্ঠায়](https://github.com/storytold/craft-anything/releases) প্রকাশিত হয়;
>   এগুলো এখনও আলফা।
>
> [docs/STATUS.md](docs/STATUS.md)-এ বিস্তারিত এবং প্রতিটি অংশ কীভাবে যাচাই করা হয়েছে,
> [docs/tool-status.md](docs/tool-status.md)-এ প্রতিটি টুলের তালিকা, আর
> [docs/ROADMAP.md](docs/ROADMAP.md)-এ ধাপে ধাপে পরিকল্পনা আছে। সমস্যা জানাতে issue খুলুন,
> অথবা [Discord-এ](https://discord.gg/artcraft) জানান কী ভেঙেছে।

**দায়িত্বশীল ব্যবহার।** নিজের মালিকানাধীন বা পরীক্ষা করার অনুমতি আছে এমন সফটওয়্যারেই Craft
Anything ব্যবহার করুন। এটি DRM, লগইন বা অ্যান্টি-চিট এড়িয়ে যায় না। পুনর্নির্মাণে প্রমাণ থেকে
বিন্যাস, ধরন ও আচরণ তৈরি করা হয়; আপনি যে লোগো, ছবি বা লেখা নিজের বলে নিশ্চিত করেননি বা
ব্যবহারের অনুমতি নেই, সেগুলো কপি না করতে এজেন্টকে বলা হয়।

**Dependency ইনস্টল করলে কোড চলে।** বিল্ডার কোনো প্রজেক্টের dependency ইনস্টল করলে কমান্ডগুলো
আপনার কম্পিউটারে চলে এবং প্যাকেজগুলো ইনস্টল হওয়ার সময় কোড চালাতে পারে। npm ডিফল্টভাবে প্রতিটি
প্যাকেজের install script চালায়, আর Rust build script ও Python source package-ও নিজস্ব সেটআপ
কোড চালায়। এই প্রজেক্টে আগে দেখা হয়নি এমন ধরনের কমান্ড (`npm`, `cargo`…) চালানোর আগে Craft
Anything অনুমতি চায়। `npm`-এর জন্য "always allow" বেছে নিলে পরের সব npm কমান্ড আর জিজ্ঞেস
না করেই চলবে, তাই শুধু বিশ্বস্ত dependency-সহ প্রজেক্টে তা করুন। npm package-এর install
script ছাড়া ইনস্টল করতে চালান `npm install --ignore-scripts`।

## <a id="downloads"></a>ডাউনলোড

GitHub-এর [সর্বশেষ রিলিজে](https://github.com/storytold/craft-anything/releases/latest) নিচের
সব বিল্ড আছে; [সব রিলিজে](https://github.com/storytold/craft-anything/releases) পুরোনো
সংস্করণ ও তাদের নোট আছে। ফাইলের নামের `<ver>` হলো সংস্করণ নম্বর এবং `SHA256SUMS.txt`-এ প্রতিটি
ফাইলের checksum দেওয়া আছে।

### <a id="windows"></a>Windows

| বিল্ড | ইনস্টলার | পোর্টেবল |
|---|---|---|
| x64 (৬৪-বিট Intel/AMD) | `craft-anything-<ver>-windows-x64.msi` | `craft-anything-<ver>-windows-x64-portable.zip` |
| arm64 (Snapdragon ও অন্যান্য ARM PC) | `craft-anything-<ver>-windows-arm64.msi` | `craft-anything-<ver>-windows-arm64-portable.zip` |

ইনস্টলার ও এক্সিকিউটেবল কোড-স্বাক্ষরিত। পোর্টেবল zip অ্যাপের পাশে সেটিংস সংরক্ষণ করে।

### <a id="macos"></a>macOS

ফাইলের নামের `<arch>`-এর জায়গায় Apple silicon-এর জন্য `aarch64`, Intel-এর জন্য `x86_64`
বেছে নিন। `universal` ডাউনলোড যেকোনো Mac-এ চলে।

| বিল্ড | ফাইল | নোট |
|---|---|---|
| অ্যাপ, Apple silicon বা Intel | `craft-anything-<ver>-macos-<arch>.dmg` | স্বাক্ষরিত ও notarized |
| কমান্ড-লাইন টুল, Apple silicon বা Intel | `craft-anything-cli-<ver>-macos-<arch>.zip` | স্বাক্ষরিত ও notarized; অনলাইনে যাচাই লাগে, তাই অ্যাপের ভেতরের কপিটি (নিচে) ব্যবহার করাই ভালো |

0.2.0-এর পরের সংস্করণগুলোতে অ্যাপের সঙ্গে কমান্ড-লাইন টুলও থাকে, তাই আলাদা zip লাগবে না।
কমান্ড লাইন ব্যবহার করতে অ্যাপের ভেতরের কপিটির লিংক তৈরি করুন। অ্যাপের নিজস্ব notarization-এর
আওতায় থাকায় অনলাইন যাচাই ছাড়াই macOS এটি খুলবে:

```sh
mkdir -p ~/.local/bin
ln -sf "/Applications/Craft Anything.app/Contents/MacOS/craft-anything-cli" ~/.local/bin/craft-anything-cli
~/.local/bin/craft-anything-cli --version
```

এতে অ্যাপটি `/Applications`-এ আছে ধরে নেওয়া হয়েছে; অন্য কোথাও থাকলে কমান্ডে সেই পথ দিন
(আপনার home folder `$HOME` হিসেবে লিখুন, যেমন `"$HOME/Applications/Craft Anything.app/…"`:
উদ্ধৃতির ভেতরে `~` প্রসারিত হয় না)। `ln -sf` দিলে `~/.local/bin`-এ আগে থাকা
`craft-anything-cli`—যেমন zip থেকে রাখা কপি—প্রতিস্থাপিত হয়। অ্যাপ সরালে বা নাম বদলালে
লিংকটি কাজ করবে না; নতুন অবস্থান দিয়ে কমান্ডটি আবার চালান।

অ্যাপ ছাড়া কমান্ড লাইন ব্যবহার করলেই শুধু আলাদা zip দরকার। ব্রাউজার থেকে zip ডাউনলোড করলে
"Apple could not verify craft-anything-cli" বার্তা আসতে পারে (একটি আলাদা প্রোগ্রামে
notarization যুক্ত করা যায় না, তাই macOS-কে অনলাইনে তা খুঁজতে হয়)। টার্মিনাল থেকে ডাউনলোডে
এভাবে যাচাই হয় না, তাই এটি ব্যবহার করুন:

```sh
ver=0.2.0   # রিলিজ সংস্করণ
arch=universal   # বিভক্ত রিলিজ হলে aarch64 (Apple silicon) বা x86_64 (Intel)
curl -fLO "https://github.com/storytold/craft-anything/releases/download/v$ver/craft-anything-cli-$ver-macos-$arch.zip"
ditto -x -k "craft-anything-cli-$ver-macos-$arch.zip" .
mkdir -p ~/.local/bin
mv "craft-anything-cli-$ver-macos-$arch/craft-anything-cli" ~/.local/bin/
~/.local/bin/craft-anything-cli --version
```

শুধু `craft-anything-cli` নামে চালাতে `~/.local/bin`-কে আপনার `PATH`-এ যোগ করুন।

আগে থেকেই আটকে থাকা কপি থাকলে Done চাপুন (Move to Bin নয়), তারপর
`xattr -d com.apple.quarantine <path to craft-anything-cli>` চালান, অথবা System Settings →
Privacy & Security → Open Anyway-তে অনুমতি দিন।

#### <a id="checking-macos"></a>Mac ডাউনলোড স্বাক্ষরিত ও notarized কি না যাচাই

প্রতিটি Mac রিলিজ Developer ID certificate দিয়ে স্বাক্ষরিত এবং Apple-এর মাধ্যমে notarized।
নিজে ডাউনলোড যাচাই করতে Terminal-এ এগুলো চালান (`<ver>`-এর জায়গায় সংস্করণ এবং পথগুলোর
জায়গায় আপনার পথ দিন):

```sh
# ডিস্ক ইমেজ: "accepted" এবং "source=Notarized Developer ID" মানে যাচাই সফল
spctl --assess --type open --context context:primary-signature -v "craft-anything-<ver>-macos-<arch>.dmg"
# notarization ticket যুক্ত আছে: "The validate action worked!" দেখায়
xcrun stapler validate "craft-anything-<ver>-macos-<arch>.dmg"

# ডিস্ক ইমেজ খোলার পর অ্যাপ: স্বাক্ষর যাচাই সফল হওয়া উচিত
codesign --verify --deep --strict --verbose=2 "/Volumes/<disk image name>/Craft Anything.app"
spctl --assess --type execute --verbose "/Volumes/<disk image name>/Craft Anything.app"

# কমান্ড-লাইন টুল: আলাদা প্রোগ্রামে ticket থাকে না, তাই macOS অনলাইনে যাচাই করে
codesign --verify --strict --verbose=2 ~/.local/bin/craft-anything-cli
codesign -dv --verbose=4 ~/.local/bin/craft-anything-cli 2>&1 | grep Authority
```

`Authority` লাইনে "Developer ID Application" certificate-এর নাম থাকা উচিত। কোনো যাচাই ব্যর্থ
হলে ফাইলটি চালাবেন না; ফলাফল ও release tag-সহ রিপোর্ট করুন।

### <a id="linux"></a>Linux

| ফরম্যাট | x86_64 | aarch64 (ARM64) | নোট |
|---|---|---|---|
| AppImage | `craft-anything-<ver>-linux-x86_64.AppImage` | `craft-anything-<ver>-linux-aarch64.AppImage` | যেকোনো জায়গায় চলে; [AppImageUpdate](https://github.com/AppImageCommunity/AppImageUpdate) (`.zsync` ফাইল) দিয়ে নিজে আপডেট হয় |
| Flatpak | `craft-anything-<ver>-linux-x86_64.flatpak` | `craft-anything-<ver>-linux-aarch64.flatpak` | স্যান্ডবক্সে চলে, তাই ওয়েবসাইট বিশ্লেষণের জন্য দরকারি আপনার কম্পিউটারের ব্রাউজার শুরু করতে পারে না, কিংবা বিল্ডের জন্য দরকারি কম্পাইলার ও টুলচেইন (Rust, C compiler, Unity বা Unreal) ব্যবহার করতে পারে না; এ কাজগুলোর জন্য অন্য প্যাকেজ নিন; `flatpak install --user <file>` |
| Debian/Ubuntu | `craft-anything-<ver>-linux-x86_64.deb` | `craft-anything-<ver>-linux-aarch64.deb` | |
| Fedora/RHEL/openSUSE | `craft-anything-<ver>-linux-x86_64.rpm` | `craft-anything-<ver>-linux-aarch64.rpm` | |
| Tarball | `craft-anything-<ver>-linux-x86_64.tar.gz` | `craft-anything-<ver>-linux-aarch64.tar.gz` | যেকোনো জায়গায় extract করুন |

RISC-V (riscv64) বিল্ড `craft-anything-<ver>-linux-riscv64.tar.gz`,
`craft-anything-<ver>-linux-riscv64.deb` এবং `craft-anything-<ver>-linux-riscv64.rpm` হিসেবে
পাওয়া যায়।

AppImage-এর সঙ্গে CLI-ও আছে: MCP client-এর জন্য `<AppImage> --cli <command>` (যেমন
`<AppImage> --cli mcp`) চালান, অথবা AppImage-টির `craft-anything-cli` নামের একটি লিংক তৈরি
করে সেটি চালান।

### <a id="freebsd"></a>FreeBSD

বর্তমানে সর্বনিম্ন সমর্থিত FreeBSD সংস্করণ 15.1। এখনকার আগে থেকে তৈরি আর্কাইভগুলো
FreeBSD 15.1-STABLE-এর জন্য তৈরি; এর চেয়ে পুরোনো FreeBSD সমর্থিত নয়।

| বিল্ড | ফাইল |
|---|---|
| x86_64 | `craft-anything-<ver>-freebsd-x86_64.tar.gz` |
| aarch64 (ARM64) | `craft-anything-<ver>-freebsd-aarch64.tar.gz` |

### <a id="web-webassembly"></a>Web (WebAssembly)

| বিল্ড | ফাইল | নোট |
|---|---|---|
| ব্রাউজার ভিউয়ার | `craft-anything-web-<ver>.zip` | ব্রাউজারেই ফাইলটি কী তা জানায় (ফাইলটি কখনো ব্রাউজারের বাইরে যায় না); যেকোনো static web server-এ ফোল্ডারটি host করুন ([packaging/web/README.md](packaging/web/README.md)) |

<br>

<p align="center">
  <a href="https://discord.gg/artcraft"><img alt="Discord-এ ArtCraft কমিউনিটিতে যোগ দিন" src="https://img.shields.io/badge/Join%20us%20on%20Discord-5865F2?style=for-the-badge&logo=discord&logoColor=white" height="40"></a>
</p>

<h3 align="center">আমাদের সঙ্গে কিছু তৈরি করুন</h3>

<p align="center">
  আমাদের Discord-এ সব ধরনের শিল্পী একসঙ্গে থাকেন: কেউ ছবি আঁকেন, ছবি তোলেন, ইলাস্ট্রেশন করেন,
  চলচ্চিত্র সম্পাদনা করেন, টাইপ সাজান, আবার কেউ এখনও বুঝে উঠছেন কী তৈরি করতে ভালো লাগে।
  কী করছেন তা ভাগ করুন, সাহায্য চান, কী কাজ করছে না জানান, অথবা এই টুলগুলো দিয়ে কী করাতে চান
  বলুন। আপনার মাধ্যম যাই হোক, কত দিন ধরে করছেন তা যাই হোক—আপনাকে স্বাগত।
</p>

<p align="center">
  <a href="https://discord.gg/artcraft"><b>discord.gg/artcraft</b></a> ·
  <a href="https://getartcraft.com/">getartcraft.com</a> ·
  <a href="https://getartcraft.com/apps">Crafting অ্যাপসমূহ</a> ·
  <a href="https://github.com/storytold/craft-anything">Craft Anything</a>
</p>

---

## <a id="craft-app-suite"></a>Craft অ্যাপসমূহ

| | অ্যাপ | কী কাজে লাগে | কোড | আরও জানুন |
|:-:|---|---|---|---|
| <img src="https://raw.githubusercontent.com/storytold/photocraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.photocraft.png" alt="" width="32" height="32"> | **PhotoCraft** | ছবি সম্পাদনা: layer, mask, লেখা এবং আসল PSD ফাইল | [GitHub](https://github.com/storytold/photocraft) | [ওয়েবসাইট](https://getartcraft.com/apps/photocraft) |
| <img src="https://raw.githubusercontent.com/storytold/vectorcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.vectorcraft.png" alt="" width="32" height="32"> | **VectorCraft** | ভেক্টর ইলাস্ট্রেশন | [GitHub](https://github.com/storytold/vectorcraft) | [ওয়েবসাইট](https://getartcraft.com/apps/vectorcraft) |
| <img src="https://raw.githubusercontent.com/storytold/filmcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.filmcraft.png" alt="" width="32" height="32"> | **FilmCraft** | ভিডিও সম্পাদনা, রং ও শব্দ | [GitHub](https://github.com/storytold/filmcraft) | [ওয়েবসাইট](https://getartcraft.com/apps/filmcraft) |
| <img src="https://raw.githubusercontent.com/storytold/lightcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.lightcraft.png" alt="" width="32" height="32"> | **LightCraft** | ছবির লাইব্রেরি ও raw development | [GitHub](https://github.com/storytold/lightcraft) | [ওয়েবসাইট](https://getartcraft.com/apps/lightcraft) |
| <img src="https://raw.githubusercontent.com/storytold/pdfcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.pdfcraft.png" alt="" width="32" height="32"> | **PdfCraft** | PDF পড়া, সাজানো ও সুরক্ষিত রাখা | [GitHub](https://github.com/storytold/pdfcraft) | [ওয়েবসাইট](https://getartcraft.com/apps/pdfcraft) |
| <img src="https://raw.githubusercontent.com/storytold/effectcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.effectcraft.png" alt="" width="32" height="32"> | **EffectCraft** | মোশন গ্রাফিক্স ও ভিজ্যুয়াল এফেক্ট | [GitHub](https://github.com/storytold/effectcraft) | [ওয়েবসাইট](https://getartcraft.com/apps/effectcraft) |
| <img src="https://raw.githubusercontent.com/storytold/designcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.designcraft.png" alt="" width="32" height="32"> | **DesignCraft** | পৃষ্ঠা বিন্যাস ও প্রকাশনা | [GitHub](https://github.com/storytold/designcraft) | [ওয়েবসাইট](https://getartcraft.com/apps/designcraft) |
| <img src="https://raw.githubusercontent.com/storytold/figcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.figcraft.png" alt="" width="32" height="32"> | **FigCraft** | ইন্টারফেস ডিজাইন ও প্রোটোটাইপ তৈরি | [GitHub](https://github.com/storytold/figcraft) | [ওয়েবসাইট](https://getartcraft.com/apps/figcraft) |
| <img src="https://raw.githubusercontent.com/storytold/wordcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.wordcraft.png" alt="" width="32" height="32"> | **WordCraft** | লেখা ও নথি তৈরি | [GitHub](https://github.com/storytold/wordcraft) | [ওয়েবসাইট](https://getartcraft.com/apps/wordcraft) |
| <img src="https://raw.githubusercontent.com/storytold/soundcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.soundcraft.png" alt="" width="32" height="32"> | **SoundCraft** | অডিও রেকর্ড ও সম্পাদনা | [GitHub](https://github.com/storytold/soundcraft) | [ওয়েবসাইট](https://getartcraft.com/apps/soundcraft) |
| <img src="https://raw.githubusercontent.com/storytold/deckcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.deckcraft.png" alt="" width="32" height="32"> | **DeckCraft** | উপস্থাপনা ও স্লাইড তৈরি | [GitHub](https://github.com/storytold/deckcraft) | [ওয়েবসাইট](https://getartcraft.com/apps/deckcraft) |
| <img src="https://raw.githubusercontent.com/storytold/cadcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.cadcraft.png" alt="" width="32" height="32"> | **CADCraft** | কম্পিউটার-সহায়তায় ডিজাইন | [GitHub](https://github.com/storytold/cadcraft) | [ওয়েবসাইট](https://getartcraft.com/apps/cadcraft) |
| <img src="https://raw.githubusercontent.com/storytold/gridcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.gridcraft.png" alt="" width="32" height="32"> | **GridCraft** | স্প্রেডশিট ও তথ্য | [GitHub](https://github.com/storytold/gridcraft) | [ওয়েবসাইট](https://getartcraft.com/apps/gridcraft) |
| <img src="https://raw.githubusercontent.com/storytold/texturecraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.texturecraft.png" alt="" width="32" height="32"> | **TextureCraft** | 3D texture আঁকা | [GitHub](https://github.com/storytold/texturecraft) | [ওয়েবসাইট](https://getartcraft.com/apps/texturecraft) |
| <img src="https://raw.githubusercontent.com/storytold/materialcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.materialcraft.png" alt="" width="32" height="32"> | **MaterialCraft** | node-ভিত্তিক procedural material | [GitHub](https://github.com/storytold/materialcraft) | [ওয়েবসাইট](https://getartcraft.com/apps/materialcraft) |
| <img src="https://raw.githubusercontent.com/storytold/craft-anything/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.craft-anything.png" alt="" width="32" height="32"> | **Craft Anything** | যেকোনো সফটওয়্যার কীভাবে কাজ করে দেখুন, তারপর নিজেরটি তৈরি করুন | [GitHub](https://github.com/storytold/craft-anything) | [ওয়েবসাইট](https://getartcraft.com/apps/craft-anything) |
| <img src="https://raw.githubusercontent.com/tangency-labs/solidcraft/main/assets/icons/app/linux/exports/hicolor/64x64/apps/io.tangencylabs.solidcraft.png" alt="" width="32" height="32"> | **SolidCraft** | Tangency Labs-এর parametric 3D CAD (কমিউনিটি অ্যাপ) | [GitHub](https://github.com/tangency-labs/solidcraft) | |
| <img src="https://raw.githubusercontent.com/storytold/anicraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.anicraft.png" alt="" width="32" height="32"> | **AniCraft** | 2D ভেক্টর অ্যানিমেশন | [GitHub: AniCraft](https://github.com/storytold/anicraft) | [ওয়েবসাইট](https://getartcraft.com/apps/anicraft) |
|  | **ArtCraft** | AI-সহায়তায় ছবি ও ভিডিও তৈরি | [GitHub: ArtCraft](https://github.com/storytold/artcraft) | [ওয়েবসাইট](https://getartcraft.com/) |
| <img src="https://raw.githubusercontent.com/storytold/craft-launcher/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.artcraft-launcher.png" alt="" width="32" height="32"> | **ArtCraft Launcher** | Craft অ্যাপ খুঁজুন ও ইনস্টল করুন | [GitHub: ArtCraft Launcher](https://github.com/storytold/craft-launcher) | [Releases](https://github.com/storytold/craft-launcher/releases) |
| <img src="https://raw.githubusercontent.com/storytold/fontcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.fontcraft.png" alt="" width="32" height="32"> | **FontCraft** | ফন্ট দেখুন, তুলনা করুন ও পরিচালনা করুন | [GitHub: FontCraft](https://github.com/storytold/fontcraft) | |
| <img src="https://raw.githubusercontent.com/storytold/loopcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.loopcraft.png" alt="" width="32" height="32"> | **LoopCraft** | বিট, প্যাটার্ন ও গান | [GitHub: LoopCraft](https://github.com/storytold/loopcraft) | |
| <img src="https://raw.githubusercontent.com/storytold/stencilcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.stencilcraft.png" alt="" width="32" height="32"> | **StencilCraft** | স্টেনসিল ডিজাইন ও কাটার প্রস্তুতি | [GitHub: StencilCraft](https://github.com/storytold/stencilcraft) | |

## <a id="license-and-credits"></a>লাইসেন্স ও কৃতজ্ঞতা

আপনার পছন্দ অনুযায়ী Craft Anything [MIT](LICENSE-MIT) অথবা
[Apache-2.0](LICENSE-APACHE)—এই দুই লাইসেন্সের অধীনে প্রকাশিত।
কপিরাইট (c) 2026 ArtCraft Team এবং Craft Anything-এর অবদানকারীরা
([CONTRIBUTORS.md](CONTRIBUTORS.md))। প্রয়োজনীয় নোটিশ [NOTICE](NOTICE)-এ আছে।

সঙ্গে দেওয়া ফন্ট, আইকন, ছবি এবং অন্যান্য সম্পদ নিজ নিজ উন্মুক্ত লাইসেন্সের অধীনেই থাকে; প্রতিটির
লেখক, উৎস ও লাইসেন্স [ATTRIBUTION.md](ATTRIBUTION.md)-এ দেওয়া আছে।

স্ক্রিনশটগুলোতে তাদের জন্য তৈরি নমুনা প্রজেক্ট দেখা যায়: example.com, একটি স্নেক গেম এবং একটি
ছোট ক্যালকুলেটর প্রোগ্রাম।

[`docs/brand/`](docs/brand/)-এ থাকা ArtCraft নাম, wordmark ও লোগো ArtCraft Team-এর
ট্রেডমার্ক; এই লাইসেন্সের আওতায় নয়। [`docs/brand/LICENSE-brand.txt`](docs/brand/LICENSE-brand.txt)
অনুযায়ী এগুলো শুধু অপরিবর্তিত অবস্থায় এবং শুধু এই repository ও Craft Anything-এর অংশ হিসেবে
ব্যবহার করা যাবে। Fork ও পরিবর্তিত সংস্করণ থেকে এগুলো সরাতে হবে।

<p align="center">
  <a href="https://getartcraft.com/"><img alt="ArtCraft" src="docs/brand/artcraft-mark.svg" width="28"></a><br>
  <sub><a href="https://getartcraft.com/">ArtCraft</a> টিম ও কমিউনিটির তৈরি।</sub>
</p>

---

<sub>এই পৃষ্ঠাটি [README.md](README.md)-এর বাংলা অনুবাদ। কোনো অমিল হলে ইংরেজি সংস্করণটিই প্রামাণ্য।</sub>
