<p align="center">
  <a href="https://omphalai.xyz"><img src="assets/banner-x.png" alt="OmphalAI. Your own AI server, shared by several people." width="100%"></a>
</p>

<p align="center">
  <a href="https://omphalai.xyz"><img src="https://img.shields.io/badge/Try_it_live-omphalai.xyz-5b5bd6?style=for-the-badge" alt="Try it live at omphalai.xyz"></a>
  <a href="https://x.com/OmphalAI"><img src="https://img.shields.io/badge/@OmphalAI-000000?style=for-the-badge&logo=x&logoColor=white" alt="OmphalAI on X"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-a8834f?style=for-the-badge" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/Built_with-Rust-3a3a40?style=for-the-badge&logo=rust&logoColor=white" alt="Built with Rust">
</p>

<p align="center">
  <b>Run a language model on your own computer and share it with your team, family or apps.</b><br>
  One program, one model in memory, a key for each person. Works with apps made for OpenAI.
</p>

<p align="center">
  <a href="#try-it-in-ten-seconds">Try it</a> ·
  <a href="#run-your-own">Run your own</a> ·
  <a href="#connect-an-app">Connect an app</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="README.id.md">Bahasa Indonesia</a>
</p>

<p align="center">
  <img src="assets/demo.webp" alt="A short film of OmphalAI: a question answered in the chat box, several users sharing one model, and the two lines of code that connect an app." width="800">
</p>

## Try it in ten seconds

No account and no key. Open [omphalai.xyz](https://omphalai.xyz), or ask from a terminal:

```sh
curl https://omphalai.xyz/v1/chat/completions \
  -H "Content-Type: application/json" \
  -d '{"messages": [{"role": "user", "content": "Write a four line poem about the sea."}]}'
```

The public server runs a small model (Qwen2.5 0.5B) on a small machine, so check what it says. Visitors get 5 short questions a minute.

## Why OmphalAI

| | |
| --- | --- |
| **Your computer, your conversations** | The model runs where you start it. The log has names, token counts and times, never questions or answers. |
| **One model, many users** | The model is loaded once. Answers take turns, one step each, and whoever has the fewest in progress goes first. |
| **A key and limits for each person** | Set requests a minute, tokens a day and answers at once. Changes work without a restart, and only a fingerprint of each key is stored. |
| **Follow-ups start sooner** | A finished conversation stays in memory, so only the new part is read. It is never shared between users. |
| **Graphics card or processor** | Runs on either. `--gpu` and `--cpu` choose. |
| **A live page included** | Chat box, live status, connection help and an admin page, all inside the one program. |

## Run your own

You need [Rust](https://rustup.rs).

```sh
git clone https://github.com/OmphalAI/OmphalAI.git
cd OmphalAI
cargo build --release
./target/release/omphalai serve Qwen/Qwen2.5-0.5B-Instruct
```

The model is downloaded from Hugging Face the first time. Then open `http://localhost:8080`.

| Model | Memory needed | Good for |
| --- | --- | --- |
| `Qwen/Qwen2.5-0.5B-Instruct` | about 0.7 GB | Trying it out |
| `Qwen/Qwen2.5-1.5B-Instruct` | about 1.7 GB | Better answers |

> [!NOTE]
> On Linux, downloading models also needs the OpenSSL headers (`libssl-dev`). Build with `--no-default-features` to leave the download out.

## Connect an app

Make a key, then change the address and the key in any app made for OpenAI:

```sh
omphalai keys add budi --per-minute 30 --per-day 200000 --parallel 2
```

```python
from openai import OpenAI

client = OpenAI(
    base_url="http://localhost:8080/v1",
    api_key="YOUR_KEY",
)
answer = client.chat.completions.create(
    model="any",
    messages=[{"role": "user", "content": "Hello!"}],
)
print(answer.choices[0].message.content)
```

## How it works

```mermaid
flowchart LR
    A["Apps made for OpenAI"] -->|key| L
    B["Page and chat box"] --> L
    L["Keys and limits"] --> Q["Fair queue"]
    Q --> M["One model in memory"]
    M --> G["Graphics card or processor"]
    M <--> C["Conversation memory, separate for each user"]
```

| Address | What it does |
| --- | --- |
| `POST /v1/chat/completions` | Answers a conversation, whole or streamed |
| `POST /v1/completions` | Continues a text |
| `GET /v1/models` | Names the model |
| `GET /v1/status` | Live numbers |
| `GET /health` | Says whether the server is up |

<details>
<summary><b>All key commands, and opening it to the internet</b></summary>

```sh
omphalai keys add me --admin     # sees everybody's usage
omphalai keys list
omphalai keys remove budi
omphalai help                    # all options
```

Without keys, anyone on this computer can use the server. After the first key, every request needs one.

To open it to the internet, put it behind an HTTPS proxy and add `--allow-host your.domain`. Add `--guests` to let visitors try it without a key, with small limits.

</details>

<details>
<summary><b>What it cannot do</b></summary>

Embeddings, guaranteed JSON, required tool calls, several answers to one request, and logprobs. A request for one of these gets a clear error.

</details>

<details>
<summary><b>Run the tests</b></summary>

```sh
cargo test --release -p omphalai
```

</details>

## Credits and license

The AI engine comes from [Pythia](https://github.com/PythiaLearning/pythia); the server is new. [NOTICE.md](NOTICE.md) says which code comes from where.

MIT, see [LICENSE](LICENSE). `crates/server/src/gsap.js` is GSAP, under [its own free license](https://gsap.com/standard-license).
