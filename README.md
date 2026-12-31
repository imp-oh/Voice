# Voice · 实时语音听写胶囊

<p align="center"><img src="docs/icon.png" alt="Voice icon" width="112"></p>

一个用 **Rust GUI (eframe/egui)** 写的、常驻悬浮的语音听写工具：一条 540×84 的胶囊悬浮条，
把光标放进任意输入框，点麦克风或按快捷键说话，**定稿文字会自动打到你正在输入的地方**；
识别由本地 **Qwen3-ASR-1.7B**（NVIDIA GPU / CUDA）完成，全程离线，音频不出本机。

<p align="center"><img src="docs/screenshot.png" alt="Voice overview" width="760"></p>

<p align="center">
  <img src="docs/screenshots/pill-idle.png" alt="待机胶囊" width="400">
  <img src="docs/screenshots/pill-listening.png" alt="聆听中胶囊" width="400"><br>
  <img src="docs/screenshots/messages.png" alt="消息面板" width="400">
  <img src="docs/screenshots/settings.png" alt="设置面板" width="400"><br>
  <img src="docs/screenshots/speak.png" alt="朗读条、二次元 Q 版小人动效与语速倍率" width="400">
</p>

> A tiny always-on-top call-style capsule bar for real-time local speech-to-text (dictation)
> with Qwen3-ASR-1.7B. Rust GUI (eframe/egui + cpal) + Python sidecar over stdio JSON-lines.
>
> GitHub 仓库：<https://github.com/imp-oh/Voice> · 运行版下载：<https://github.com/imp-oh/Voice/releases>

## 功能

- **悬浮胶囊条**：无边框、透明、默认始终置顶（设置里可关闭；关闭后按普通窗口层级显示，会被其他应用遮挡并出现在任务栏/Alt+Tab，点击胶囊可见部分会自动升到普通窗口最前且不抢键盘焦点，再点击其他软件时胶囊会自动回落到该软件下方，重新打开开关即恢复置顶）、不抢焦点、置顶时不进任务栏 / Alt+Tab；整条胶囊可拖动，外面没有任何矩形背景（Win32 圆角区域裁剪）。
- **二次元 Q 版小人图标动效**：胶囊左侧是一枚 Q 版猫耳耳机少女图标，使用本机 Tela 以 2×2 角色图（`first_frame` 图生视频，512×512、2 秒）生成 16 段动作视频：待机睁眼、待机眨眼、聆听挥手、专注聆听（手扶耳机）、闭眼唱歌、暂停、托腮思考、歪头困惑、完成开心、欢呼庆祝、眨眼打招呼、困倦打哈欠、趴着打盹、调耳机/设置、被拎起惊讶、害羞捂脸；再由 `scripts/build_mascot_anims.py` 每段均匀抽取 16 帧、品红背景色度抠图、统一裁切缩放为 144×144 透明帧（16×16 = 256 帧）并嵌入 exe；播放采用 ping-pong 往返循环（眨眼为单向完整播放），首尾自然衔接。状态映射：默认待机并约每 6 秒眨眼一次；开始聆听时挥手，检测到说话/interim 时切换为专注聆听；朗读中唱歌、暂停时暂停手势；模型加载、模型下载、运行环境安装和朗读首音缓冲时托腮思考；听写或语音边车失败时显示困惑；朗读完成、下载/环境就绪后显示开心；模型就绪、下载/环境完成或听写文字成功上屏时欢呼；鼠标悬停小人时眨眼打招呼；空闲 20 秒困倦打哈欠、45 秒趴着打盹（悬停或操作即唤醒）；打开设置/选择目录/录制热键时调耳机，播报页的自定义音色/参考音频面板显示害羞捂脸，拖动胶囊时显示被拎起惊讶。代码额外叠加活动光晕、地面阴影、悬停/按下反馈与少量粒子，右侧波形仍是独立音频反馈（聆听时橙→黄实时跳动，朗读时琥珀色律动，待机时灰蓝缓波），与小人完全分离不再被踩踏，挂断后恢复安静深灰，红色 ✕ 结束键变为绿色「开始通话」键。朗读进行中（含暂停）如果朗读条被设置/消息面板挡住，点击左侧小人即可重新打开当前朗读条；没有在朗读时点击小人不会打开朗读面板。
- **语音听写注入**：定稿（final）通过 `SendInput`（Unicode）逐字输入到当前前台窗口的光标处；interim 只显示在消息面板不注入；默认不加空格、不自动回车（可在设置里开关）。挂断只结束本次聆听，绝不退出应用。
- **消息面板**：单一圆角卡片，消息为右对齐橙色气泡 + 白字（只显示文字本身），识别中的 interim 带跳动省略号；底部「历史 N 句 / 复制 / 清空」。
- **全局快捷键（可自行按键录制）**：
  - 开始/停止聆听：默认 `Ctrl+Alt+Space`，若被占用自动回退（本机回退为 `Ctrl+Shift+Space`）；
  - 预交上屏：默认 `Ctrl+Alt+Enter`，聆听中随时把当前 interim 文字立刻填入光标处，该句定稿后不再重复注入。
  - 朗读选中文字：默认 `Ctrl+Alt+R`，把当前选中的文字（或剪贴板文本）送去语音播报。
  - 设置里的快捷键字段直接点击后**按键盘录制新组合**（需含 Ctrl 或 Alt，Esc 或点别处取消），立即重新注册。
  - 热键开关与录制好的组合会保存到 `.voice-studio.json` 的 `hotkeys` 字段，重启自动恢复；已保存/录制的组合在注册失败时不会被自动覆盖，只有内置默认组合被其他程序占用时才会自动回退。
- **语音播报（朗读选中文字）**：在任意应用选中文字后按朗读热键（默认 `Ctrl+Alt+R`，设置里可开关/按键录制），自动复制选中文本（用模拟 Ctrl+C 抓取并还原原剪贴板；没选中时回退读剪贴板），胶囊展开「朗读条」显示文本与状态，朗读条上可直接用紧凑的**语速下拉**（0.50×–1.50×）切换播放倍率，并与「暂停朗读 / 继续朗读 / 从头重读 / 关闭」按钮放在同一行；切换是**在播放基础上直接改播放倍率**（保持当前进度，不重新合成、不从头重播）。播放中点击「暂停朗读」会立即冻结当前播放队列并挂起语音边车当前句的生成；在暂停状态点击「继续朗读」从**中断的精确采样位置**原样续播（不重新合成、不回开头），点击「从头重读」才会重新开始。由本地语音边车流式合成、边合成边播放，播放线程带 **1.5 秒预缓冲** 和 **低水位暂停/恢复**（缓存低于 0.35 秒时暂停消耗音频、等到缓存回到 1.0 秒再续播，音频合成结束时立即播完，朗读条显示「缓冲中 · 等待缓存」）；可在「播报」Tab 切换引擎：**CosyVoice2-0.5B**（默认，支持音色风格指令与参考音频克隆，首段约 2–3 秒）或轻量 **Kokoro-82M-v1.1-zh**（仅 327 MB，中文 4 女声 + 4 男声发音人，首音约 0.2 秒，适合追求低占用/快响应）；**朗读中（包括暂停状态）切换引擎或模型目录会延迟到本次朗读结束/停止后再生效**，不会打断当前音频或清空暂停进度，切到设置页后再点左侧小人也能回到暂停的朗读条继续朗读。长文本自动按句切片（中文约 54 字 / 英文约 110 字为上限，优先按句末标点切），首句准备好即开始播放，后续句子在后台继续合成；再次按朗读热键会打断当前朗读并朗读新选中的内容。
- **设置面板**（Apple 风格分组卡片，深色 + 橙色主题）：顶部 **听写 / 播报 / 快捷键 / 模型** 四段式 Tab 切换。
  - **听写**：输入设备选择（默认「跟随系统默认（自动）」）、模型目录选择（文件夹选择器，选择后立即重启识别进程）、听写模式 / 自动回车 / 句末加空格开关；后台每 ~0.85 秒监听输入设备列表与 Windows 系统默认输入端点：蓝牙/耳机接入或断开时自动跟随新的系统默认麦克风（正在聆听时自动切换到新设备并重开采集流，旧设备消失且暂无可用设备时保持通话状态等待设备重新接入）；手动选中的设备在仍存在时保持不变，被拔出后自动回退到跟随默认模式，下拉中系统默认设备标有「系统默认」。**窗口**分组提供「始终置顶」开关（保存到 `.voice-studio.json`，关闭后窗口按普通窗口层级显示、可被其他应用遮挡并显示在任务栏/Alt+Tab，点击胶囊会自动升到普通窗口最前且不抢键盘焦点，之后点击其他软件会自动落回该软件下方；重新打开即可恢复置顶）。
  - **播报**：**语音引擎**切换（CosyVoice2-0.5B / Kokoro-82M）；CosyVoice2 下可选音色预设（默认 / 温柔女声 / 沉稳男声 / 活泼少女 / 新闻播报）或「自定义」。自定义里支持：**参考音频克隆**（「选择音频…」上传 6–20 秒清晰人声，wav/flac/ogg/mp3、≥16 kHz、≤30 秒；填写「参考文字」可缓存说话人特征、提升相似度；留空则走 cross-lingual 模式；不选参考音频时使用「风格描述」自然语言控制语气，如「用俏皮的小女孩语气轻声说这句话。」）；Kokoro 下可选 8 个中文发音人（女 1–4 / 男 1–4，对应 `zf_001..004`、`zm_009..012`）；两引擎共用 **语速滑杆 0.50×–1.50×**（步进 0.05）。语音边车始终按自然 1.0× 合成，语速由播放线程的重采样倍率实时实现：播放中改倍率会立即作用于下一采样点，保持当前播放进度与队列，不重新合成、不重播（声调会随倍率自然升降）。这些设置连同参考音频路径/参考文字保存在 `.voice-studio.json`，下次启动自动恢复。
  - 朗读条的语速改为单行紧凑下拉，不再占满一整行：与「暂停朗读 / 继续朗读 / 从头重读 / 关闭」同一行、位于按钮左侧；选中后立即改变当前播放倍率（不重播），暂停中也可以先改倍率再继续。
  - 参考音频支持 **wav / flac / ogg / mp3**（soundfile 0.14 + libsndfile 1.2.2 已内置 MP3 解码；mp3 无需 ffmpeg）。
  - **快捷键**：开始/停止、预交上屏、朗读选中文字三个热键的开关与按键录制字段。
  - **模型**：应用内模型管理器。**下载源**可在 **ModelScope / HuggingFace** 间切换（HuggingFace 直连不可达时自动改用 `hf-mirror.com`）；**运行环境**行会检测模型下载器使用的 Python，未找到时显示「未安装（需 Python）」——点「**一键安装**」自动下载官方便携 Python 3.12.8 到 exe 同级 `runtime/python/` 并安装 `requests` / `huggingface_hub` / `modelscope`（**无需电脑预装 Python、无需管理员权限**，约 15–60 秒）；点「**安装听写**」会在同一便携 Python 中继续安装本地听写依赖 `qwen-asr`（检测到 NVIDIA 显卡时自动安装 CUDA 11.8 版 PyTorch 2.7.0，约 2–3 GB，需几分钟）；点「**安装朗读**」会安装 Kokoro 朗读依赖（`kokoro` / `misaki` / `spacy` / 中文文本前端 / espeak-ng，检测到 NVIDIA 显卡时同样复用或安装 CUDA 版 PyTorch，已装听写环境时只需约几十秒到一两分钟），之后下载 Kokoro-82M 并点「使用」，按朗读热键即可直接朗读；日志在 `logs/env-install.log`。安装就绪后即可一键下载 ASR 模型（Qwen3-ASR-1.7B · 4.4 GB / Qwen3-ASR-0.6B · 1.9 GB，下载完成后点「使用」即可切换识别模型并自动重启边车）；一键下载 TTS 模型（CosyVoice2-0.5B 或 Kokoro-82M，含中文发音人）；「自定义地址」支持粘贴 ModelScope/HuggingFace 模型页链接、`owner/name` 仓库名，或直接填 zip / 单文件直链；所有模型统一落到 exe 同级 `models/` 目录，界面显示实时大小/阶段/耗时与错误信息，日志在 `logs/download.log`。
  - 底部状态与「退出应用」。
- **应用图标**：使用 Q 版动画角色（橙发猫耳耳机少女），深色圆角底 + 橙色光晕；`scripts/build_icon.py` 从 `app/mascot_sheet.png` 的待机角色格生成多尺寸 `icon.ico`（16–256）、`icon.png` 与 `icon_256.rgba`，分别嵌入 exe 资源与窗口图标。
- **离线 & 本地**：模型权重在本地（默认 `models/Qwen3-ASR-1.7B`），不上传任何音频。

## 打包与运行

### 直接运行打包产物

```text
dist/Voice/
  Voice.exe      ← release 版，内嵌图标
  Start.bat             ← 双击启动
  icon.ico / icon.png
  asr/asr_worker.py     ← Python 边车
  asr/tts_worker.py     ← 朗读边车
  scripts/              ← 模型下载器、便携环境安装脚本、启动脚本
  models/               ← 首次启动自动创建（与 exe 同级）；每个模型一个子文件夹
  README.md / LICENSE
```

**复制到另一台电脑（无需安装 Python）**：把整个 `Voice` 文件夹（或 `Voice-win64.zip` 解压后的文件夹）复制过去，双击 `Start.bat` 即可；**只复制单个 `Voice.exe` 到任意目录（例如 `D:\AI\x\`）也可以**——首次启动会自动把内置的 `asr/asr_worker.py`、`asr/tts_worker.py`、`scripts/model_download.py`、`scripts/bootstrap_env.ps1`、`setup*.ps1` 与启动脚本释放到 exe 同级目录，并把该目录作为根目录（与当前工作目录无关）。所有脚本和下载路径都以 exe / 脚本所在目录解析，不依赖 `./` 或当前工作目录，也不要求目标电脑预装 Python。

1. 打开齿轮 →「模型」→「运行环境」若显示「未安装（需 Python）」，点「**一键安装**」：自动把便携 Python 下载到 `runtime/python/` 并装好模型下载依赖（不用先装 Python）。
2. 首次启动会自动在 exe 同级创建 `models/` 目录；点对应模型右侧「下载」，完成后点「使用」即可。模型统一下载到 `models/<模型名>/`（Qwen3-ASR-1.7B、Qwen3-ASR-0.6B、CosyVoice2-0.5B、Kokoro-82M-v1.1-zh…），直接打开该文件夹就能管理/备份/替换模型，无需手动记路径。
3. 想在本机直接听写，再点「**安装听写**」（或在程序目录运行 `scripts\setup.ps1`，脚本同样会自动获取便携 Python）。
4. 想用语音播报（Kokoro-82M，推荐，仅 327 MB）：下载 Kokoro 模型后点「使用」之前，先在「运行环境」点「**安装朗读**」安装 Kokoro 依赖；装好后按 `Ctrl+Alt+R` 即可朗读选中文字。CosyVoice2 语音克隆所需完整运行时（含 CosyVoice 源码）请运行 `scripts\setup-tts.ps1`（需要 Git 与 NVIDIA 显卡）。

- 边车 Python 查找顺序：`VOICE_STUDIO_PYTHON` / `VOICE_STUDIO_TTS_PYTHON` 环境变量 → 项目根 `.venv`（朗读为 `.venv-tts`）→ 便携运行时 `runtime/python/python.exe` → PATH 里的 `python`。
- 便携环境由 `scripts/bootstrap_env.ps1` 安装：默认 `-Component download`（仅下载依赖），`-Component asr`（加装 `qwen-asr` + CUDA PyTorch），`-Component tts`（加装 Kokoro 朗读依赖），`-Component all`（下载 + 听写 + Kokoro 朗读）；从 NuGet 官方源下载 Python 3.12.8（含 pip/venv），失败自动尝试备用源，pip 安装失败自动切换 PyPI 镜像。
- 压缩包：`dist/Voice-win64.zip`（不含模型与 Python 运行时；首次使用时由应用内按钮安装便携运行时，或直接复制开发机的 `.venv`/`runtime` 目录）。

### Linux x64

发布包为 `dist/Voice-linux-x64.tar.gz`，解压得到 `Voice-linux-x64/` 目录（x86_64，glibc 2.31+）：

1. 系统需有 `libasound2`、`libx11-6`、`libxkbcommon0`、`libwayland-client0` 与可用的 OpenGL 驱动（常见桌面发行版通常已安装）；Debian/Ubuntu 可执行 `sudo apt-get install libasound2 libx11-6 libxkbcommon0 libwayland-client0`。
2. 在解压目录或 Debian 安装后（`voice-setup`），可执行 `bash scripts/setup-linux.sh [--component download|asr|tts|all]`：自动创建 `.venv`；`download` 只安装 `requests`/`huggingface_hub`/`modelscope`，`asr` 加装 `qwen-asr`（检测到 NVIDIA GPU 时安装 CUDA 11.8 版 PyTorch），`tts` 加装 Kokoro 朗读依赖，`all` 全部安装；也可直接在应用「模型 → 运行环境」点击「**一键安装** / **安装听写** / **安装朗读**」，界面会调用该脚本并在 `logs/env-install.log` 记录安装日志。
3. 运行 `./Start.sh` 启动；模型可点应用内「模型」页下载到 exe 同级 `models/`，或命令行：`./.venv/bin/python scripts/model_download.py --models-dir models --preset qwen3-asr-1.7b --source modelscope`。
4. 可选：运行 `./install-desktop.sh` 把 `Voice` 添加到桌面应用菜单（自动写入当前解压目录的绝对路径与图标）。
5. Debian / Ubuntu 也可以使用安装包：`dist/voice_1.0.2_amd64.deb`（或 Release 附件）执行 `sudo apt install ./voice_1.0.2_amd64.deb`。安装后命令 `voice` 直接启动，`voice-setup` 初始化当前用户的 Python 环境（数据与模型放在 `~/.local/share/voice`，日志在 `~/.local/share/voice/logs/`），桌面应用菜单会新增 Voice 图标；卸载用 `sudo apt remove voice`。

> Linux 版当前支持界面、鼠标拖动胶囊、ALSA 麦克风采集、本地听写/朗读与模型下载；全局热键、窗口无焦点置顶样式与 `SendInput` 文本注入目前仍为 Windows 专用实现，Linux 下听写结果显示在历史中但不会自动注入到其他窗口。

### 源码运行

```powershell
# 1) 模型下载与 Python 边车环境二选一：
#    A. 启动应用后在 设置 →「模型」点「一键安装」/「安装听写」/「安装朗读」，再用界面按钮下载模型（无需预装 Python）
#    B. 命令行一次装好（脚本自动用系统/便携 Python；模型也可之后在应用内下载）
scripts\setup.ps1 -WithReadAloud

# 2) 启动（编译并运行；脚本会解析绝对路径）
scripts\start.ps1            # 或 scripts\start.ps1 -Release；或 cd app; cargo run --release
```

> 脚本内部路径全部基于 `$PSScriptRoot` / exe 所在目录解析，可从任意工作目录调用；`Start.bat` 使用 `%~dp0`。
> crates.io 镜像：`app/.cargo/config.toml` 指向 `rsproxy.cn` 加速国内下载。
> wav 回放演示（无麦克风、不注入任何窗口）：`scripts\start.ps1 --wav asr/samples/asr_zh.wav --no-inject`，点绿色开始键即可。

## 使用

1. 启动后模型约 3–4 秒加载完成，底部/设置显示「模型就绪 · CUDA」。
2. 把光标放进任意输入框（记事本、浏览器、聊天框…）。
3. 按 `Ctrl+Shift+Space`（或点胶囊上的橙色块 / 麦克风）开始聆听，对着麦克风说话。
4. 停顿约 0.7 秒自动定稿，文字自动输入到光标处并进入消息历史；也可在说话中途按 `Ctrl+Alt+Enter`（预交上屏）立刻把当前文字填入。
5. 按快捷键或点红色 ✕ 结束本次聆听（应用继续常驻后台）；点绿色键再次开始。
6. **语音播报**：在任意应用选中文字 → 按 `Ctrl+Alt+R` → 胶囊展开朗读条并开始朗读（CosyVoice2 首次使用会先加载语音模型约 7–8 秒，之后约 2–3 秒出第一段声音；切到 Kokoro 82M 后加载约 2–3 秒、之后约 0.2 秒出声）；朗读中可点「暂停朗读」冻结当前声音，再点「继续朗读」从断点继续，或点「从头重读」重新开始，也可再次按热键打断并朗读新选中的内容。朗读条底部一行可直接点语速下拉；打开齿轮 →「播报」Tab 可精细调语速（0.05 步进）、切引擎、选音色/发音人、写自定义风格，或在「自定义」里选择**参考音频**用自己的声音克隆；模型未安装时到「模型」Tab 点「下载」，下载完点「使用」即可切换。朗读中切换到了设置/消息面板时，点左侧二次元小人可重新打开朗读条。
9. **日系动漫声线**：`设置 → 播报 → 语音引擎选 CosyVoice2 → 音色选「自定义」`，在「参考音频」里选一段 6–20 秒干净、单人、无背景音乐的日系动漫台词（wav/flac/ogg/mp3 均可），把原台词填到「参考文字」（日文原文也可以）；之后在任意应用选中要朗读的文字按 `Ctrl+Alt+R`，就会用参考音频的音色克隆播报，可配合语速档调整。注意 CosyVoice2 中文/英文最稳，日语发音与夸张动漫演技有限；如果要更地道的日语萌音，需要后续接入支持日语的模型（如 Kokoro-82M 日语声库 `jf_*` 或 CosyVoice3）。
7. 齿轮打开设置、气泡打开消息面板；退出应用只在设置底部「退出应用」。
8. **模型管理**：设置 →「模型」Tab，选择 ModelScope 或 HuggingFace 下载源，点对应模型右侧「下载」；ASR 可选更小的 Qwen3-ASR-0.6B，TTS 可选 327 MB 的 Kokoro-82M；也支持粘贴模型页链接或 zip/直链到「自定义地址」。

## 一键安装与语音播报环境

**整套工具一次安装**（Python 边车环境 + 模型下载；在程序目录打开 PowerShell 后执行，脚本内部全部使用绝对路径，无需预装 Python）：

```powershell
# ASR 1.7B + 运行环境；加 -WithReadAloud 同时安装 CosyVoice2 + Kokoro 朗读环境与模型；-AsrModel 0.6B 可选更小识别模型
scripts\setup.ps1 -WithReadAloud
```

也可以只准备朗读运行时（约 3.8 GB CosyVoice2 + 327 MB Kokoro，模型也可之后在应用「模型」Tab 内点按钮下载）：

```powershell
scripts\setup-tts.ps1            # -SkipModel 只装依赖不下载模型
```

只安装便携环境/下载依赖（应用内「一键安装」按钮等价于第一条）：

```powershell
scripts\bootstrap_env.ps1                      # 便携 Python + requests/huggingface_hub/modelscope
scripts\bootstrap_env.ps1 -Component asr       # 再加 qwen-asr 与 CUDA PyTorch（有 NVIDIA 显卡时）
scripts\bootstrap_env.ps1 -Component tts       # 再加 Kokoro 朗读依赖（kokoro/misaki/spacy/中文前端）
scripts\bootstrap_env.ps1 -Component all       # 下载 + 听写 + Kokoro 朗读全部
```

要点（脚本已处理）：
- **路径不再依赖 `./` 或当前工作目录**：`Start.bat` 用 `%~dp0`；PowerShell 脚本用 `$PSScriptRoot` 推导根目录；`model_download.py` 未传 `--models-dir` 时默认就是脚本上级目录的 `models/`，图形界面始终传绝对路径。
- **无 Python 机器可一键安装**：`bootstrap_env.ps1` 从 NuGet 官方源下载便携 Python 3.12.8 到 `runtime/python/`（自带 pip、venv、标准库，不需要管理员权限或系统 Python），pip 安装失败时自动切换 PyPI 镜像；应用内「模型 → 运行环境」显示检测结果、进度与错误。
- 专用虚拟环境 `.venv-tts`（优先复用系统 CUDA torch 2.7.0；没有系统 Python 时先用便携 Python 创建 venv 并在其中安装 torch/torchaudio cu118）；**transformers 必须固定为 4.51.3 + tokenizers 0.21.4**，否则 CosyVoice2 会出现复读/乱码（这是实测踩到的坑）。
- 语音边车 `asr/tts_worker.py` 通过 stdio JSON 行协议接收 `tts` 请求（含 `speed`、`style`、`voice`、`ref_wav`、`ref_text`）并流式返回 24 kHz PCM；`--engine cosyvoice2|kokoro` 选择后端。Rust 侧由 `app/src/tts.rs` 管理进程（切换引擎/模型目录会热重启边车）、`app/src/playback.rs`（cpal）边收边播。
- **Kokoro-82M-v1.1-zh**：`KModel` + `KPipeline(lang_code='z')`（misaki[zh] + espeak-ng 英文回退）；模型目录需含 `config.json`、`kokoro-v1_1-zh.pth`、`voices/*.pt`。3090 实测加载约 2.5 秒、首音约 0.1–0.2 秒、RTF ≈ 0.015；`speed` 由模型原生时长预测支持，`style` 不适用（使用发音人 `voice`）。ModelScope 仓库不含发音人文件，下载器会自动从 HF 镜像补齐 8 个中文发音人。
- **模型下载器**：`scripts/model_download.py` 输出 JSON 进度行，支持 ModelScope `snapshot_download`、HuggingFace（`hf-mirror.com` 自动回退）、`owner/name` 仓库名、模型页 URL 以及 zip/tar/单文件直链（zip 解压带路径穿越防护）。
- **长文本切片**：`split_text` 按句末标点（。！？!?；; 换行）→ 逗号 → 硬切，中文每片 ≤54 字、英文 ≤110 字；逐片调用 CosyVoice2 流式合成并立刻吐出音频块，`first_ms` 只等第一片。
- **语速（直播放倍率）**：Rust 播放线程的 `LinearResampler` 在 `base_step = src/dst` 之上乘以实时 `speed`（`PlayCmd::SetSpeed` 原子式切换，在下一输出采样生效并保留当前 `pos/prev` 与未播队列）。因此朗读中切换倍率不会请求边车重新合成或清空进度；worker 仍保留流式 WSOLA 代码，可通过协议 `speed` 直接变速不变调（GUI 现在固定请求 1.0×，速度完全交给播放倍率）。
- **预缓冲 / 低水位续播**：`playback.rs` 的 `BufferGate` 在每条新朗读开始时先等待缓存达到 1.5 秒（或收到 `done` 立刻释放）才出声，用缓冲吸收 CosyVoice2 首段和句间合成抖动；播放中若缓存跌破 0.35 秒则保持当前队列暂停输出（静音不出杂音/欠载），等缓存回到 1.0 秒再无缝续播，播放事件经 `UiEvent::PlaybackBuffering` 反映到朗读条状态与日志。
- **暂停 / 断点续播**：`PlayCmd::Pause/Resume` 冻结 cpal 输出队列而不丢采样；边车协议新增 `pause`/`resume`，`tts_worker.py` 在流式生成器的每个 yield 点 `wait_if_paused`，暂停时挂起当前句生成器（不继续消耗 GPU、不丢音频块），恢复时从断点继续吐出剩余音频；因此「继续朗读」既不重合成也不回开头，暂停期间仍可切换语速。`取消/新请求` 会唤醒暂停并以 `newest` 机制中止旧任务。
- **始终置顶开关**：`AppSettings.default_always_on_top` 读取 `.voice-studio.json` 的 `always_on_top`（默认 true），通过 egui `ViewportCommand::WindowLevel` 切换 topmost，并在关闭置顶时将 `WS_EX_TOOLWINDOW` 换成 `WS_EX_APPWINDOW` 显示到任务栏/Alt+Tab；关闭置顶后程序轮询全局鼠标按下边沿：在胶囊上按下时调用 `win::raise_without_focus`（`HWND_TOPMOST` → `HWND_NOTOPMOST`，`SWP_NOACTIVATE`）升到普通窗口最前，在胶囊外点击其他软件时调用 `win::lower_below_foreground` 把胶囊放回当前前台窗口下方（即使该窗口此前已是前台），同时保持无焦点不抢键盘输入焦点。
- **音色风格**：`style` 非空时走 `inference_instruct2`（自动补 `<|endofprompt|>`，否则会把指令读出来）；为空走默认 zero-shot 参考音色。
- **参考音频克隆（CosyVoice2）**：`ref_wav` 非空时优先克隆——先校验文件存在、wav/flac/ogg/mp3 可读（soundfile/libsndfile 1.2.2 支持 MP3，mp3 直接可用）、采样率 ≥16 kHz、1–30 秒；有 `ref_text` 时 `add_zero_shot_spk(ref_text, ref_wav, "user_N")` 并在进程内按（路径+文本）缓存说话人特征，再用 `inference_zero_shot(zero_shot_spk_id=...)` 流式合成；无 `ref_text` 走 `inference_cross_lingual`。克隆模式忽略 `style`；语速 WSOLA 与长文切片同样生效。
- 首次按朗读热键时才懒加载模型（约 7–10 秒），之后常驻；3090 实测首段约 2–3 秒出声、长文 RTF ≈ 1.0（因此需要 1.5 秒预缓冲吸收句间抖动，>1.2× 倍率下可能阶段性等待缓存回充），显存约 2.9 GB，可与 ASR 同卡共存。
- 模型目录优先级：`--tts-model` > `.voice-studio.json` 的 `tts_model_dir` > `models/CosyVoice2-0.5B`；解释器可用 `VOICE_STUDIO_TTS_PYTHON` 覆盖。

## 命令行参数

| 参数 | 说明 |
| --- | --- |
| `--device <名称>` | 启动时选用的输入设备名称（默认系统默认输入设备） |
| `--wav <文件>` | 回放模式：开始聆听后实时回放该 wav 走同一 VAD/ASR 管线 |
| `--no-inject` | 演示/截图模式：只识别并显示历史，不向其他窗口注入文字 |
| `--model <目录>` | 指定模型目录（优先于 `.voice-studio.json` 与默认路径） |
| `--tts-model <目录>` | 当前语音引擎的模型目录（CosyVoice2 默认 `models/CosyVoice2-0.5B`，Kokoro 默认 `models/Kokoro-82M-v1.1-zh`） |
| `--tts-engine <cosyvoice2\|kokoro>` | 覆盖本次启动的语音引擎（默认读取 `.voice-studio.json` 的 `tts_engine`，初始 `cosyvoice2`） |
| `--worker-log <文件>` | 边车 stderr 日志（默认 `logs/asr-worker.log`） |
| `--app-log <文件>` | 应用事件日志（默认 `logs/app.log`） |
| `--ui-dump <文件>` | 启动约 90 帧后输出界面状态文本（调试/验收） |
| `--list-devices` | 列出输入设备后退出 |
| `--probe-mic [名称] [--seconds N] [--capture-out f.wav] [--log f.log]` | 采集探针（真实采集并跑重采样+VAD） |
| `--probe-wav <in.wav> [--capture-out f.wav] [--log f.log]` | 用 wav 跑同一重采样+VAD 探针 |

环境变量：`VOICE_STUDIO_ROOT`（项目根，默认从 exe / cwd 祖先目录查找含 `asr/asr_worker.py` 的目录；打包版即以 exe 所在目录为根）、`VOICE_STUDIO_PYTHON` / `VOICE_STUDIO_TTS_PYTHON`（自定义 Python 解释器）、`VOICE_STUDIO_PYTHON_URL`（覆盖便携 Python 下载地址）、`VOICE_STUDIO_PIP_INDEX_URL` 或 `PIP_INDEX_URL`（覆盖 pip 源）。
模型目录优先级：`--model` > 设置里保存的 `.voice-studio.json` > `models/Qwen3-ASR-1.7B`。

## 架构

```text
┌────────────── Voice.exe (Rust, eframe/egui) ──────────────┐
│  cpal 麦克风采集 ──► 重采样 16 kHz ──► 能量 VAD 切句 ──► 任务槽    │
│        ▲                                  │ partial(0.75s)/final   │
│        │ --wav 回放线程                    ▼                        │
│  egui 胶囊 UI ◄── UiEvent ── 调度线程 ──► stdio JSON-lines ──► Python 边车
│        │                                         asr/asr_worker.py
│        ├─► SendInput 注入前台光标                Qwen3-ASR-1.7B (CUDA, bf16)
│        └─► 全局热键线程（RegisterHotKey × 2）
└──────────────────────────────────────────────────────────────────┘
```

- `app/src/app.rs`：胶囊 UI（动效、圆形按钮、消息面板、Apple 风格设置面板、听写注入、热键录制）；`app/src/playback.rs` 为 cpal 播放线程与实时重采样倍率。
- `app/mascot_anims_144.bin`：16 状态 × 16 帧透明动画贴图（256 帧，144×144 RGBA），采用 RGB 帧间差分 + raw alpha 双 zlib 流无损压缩（6.58 MB，相比 21.2 MB 原始 RGBA 减少约 69%），启动时逐字节还原为与原始帧完全一致的纹理；`scripts/build_mascot_anims.py` 从 Tela 生成的 512×512 品红底动作视频（`idle/blink/listen/focused/speak/paused/think/confused/happy/cheer/wink/sleepy/doze/adjust/surprised/shy.mp4`）抽帧、抠图、统一对齐、无损压缩打包。`app/mascot_sheet.png` / `app/mascot_frames_192.rgba` 与 `scripts/build_mascot_frames.py` 保留为旧版四帧精灵图方案（2×2 角色图切四帧透明贴图）。
- `app/src/win.rs`：Win32 无焦点置顶样式、圆角区域裁剪、SendInput Unicode 注入、全局热键线程、拖动与焦点交接。
- `app/src/audio.rs`：cpal 输入设备枚举 `input_snapshot()`（同时取设备列表与系统默认端点）、后台设备监听线程 `spawn_device_watcher`（空快照防抖，避免采集流活动时枚举瞬时为空造成误切换）、`start_capture()` 按名称打开采集流；`app/src/app.rs` 的 `resolve_device_selection` 负责自动/手动设备选择策略，`retarget_capture` 在设备变化或默认切换时重开采集流。
- `app/src/pipeline.rs` / `vad.rs` / `resample.rs`：重采样、能量 VAD（20 ms 帧、自适应门限、0.7 s 静音定稿、300 ms 预卷、最长 30 s）。
- `app/src/asr.rs`：Python 边车会话（generation 标记支持换模型热重启）。
- `asr/asr_worker.py`：加载模型，stdin/stdout JSON-lines 协议（`transcribe` / `ping` / `quit`）。
- `app/build.rs` + `icon.ico` / `icon_256.rgba`：exe 资源图标与窗口图标；由 `scripts/build_icon.py` 从 `mascot_sheet.png` 的动画角色形象生成。

## 测试与验证

```powershell
cd app; cargo test                             # Rust 单元测试（重采样/VAD/WAV/协议/注入文本展开）
.venv\Scripts\python.exe asr\verify_baseline.py # 模型单条 wav 基线
.venv\Scripts\python.exe asr\test_client.py     # 边车协议 3 段真实语音
cargo run -- --list-devices
cargo run -- --probe-wav ..\asr\samples\asr_zh.wav --capture-out out.wav
```

## 已知限制

- interim 为“对当前整句反复重解码”的结果，短句或吞字时可能抖动，定稿以 final 为准。
- 默认 `cuda:0`；纯 CPU 机器暂未在 GUI 中提供 device 切换。
- 蓝牙免提耳麦偶尔出现瞬时 buffer underrun，仅记日志一次，不弹提示。
- 模型不随仓库/压缩包分发，但 Python 环境无需用户预装：应用「模型 → 运行环境」提供「一键安装」（便携 Python + 下载依赖）、「安装听写」（再加 qwen-asr/CUDA PyTorch）与「安装朗读」（再加 Kokoro 朗读依赖），`scripts/setup.ps1` 也会在无系统 Python 时自动使用便携运行时；模型在应用「模型」Tab 内一键下载（也支持 ModelScope/HuggingFace/自定义地址）。打包版以 exe 所在目录为根，首次启动即在 exe 同级自动创建 `models/`，一切脚本与模型均从该目录解析，模型统一下载到 `models/<模型名>/`（仓库开发时 `models/` 经由链接指向 `dist/Voice/models/`）；zip 不包含模型与运行时。
- 部分网络无法直连 `huggingface.co`，下载器会自动回退到 `hf-mirror.com`；若两者都不可用请改用 ModelScope 源。
- Kokoro 不支持 CosyVoice2 的自然语言风格指令与参考音频克隆（只能选发音人）；Kokoro 的英文发音依赖 espeak-ng 回退，中英混读质量不如纯中文。
- 参考音频克隆支持 soundfile 可解码的 **wav / flac / ogg / mp3**（`soundfile 0.14 + libsndfile 1.2.2` 已实测可直接读 24 kHz MP3；m4a/aac 仍不支持，如需可先用 ffmpeg 转 wav/mp3），需 ≥16 kHz、≤30 秒；参考音频很短或没有对应文字时相似度会下降，建议 6–20 秒清晰单人语音并填写参考文字。参考音频首次使用会先提取特征（约数秒）然后缓存。
- 日系动漫声线用参考音频克隆只能迁移音色/部分说话气质，CosyVoice2 以中英文训练为主，日语发音和夸张动漫演技有限；想要更纯正日语萌音需要额外接入日语模型（如 Kokoro-82M 日语声库或 CosyVoice3）。
- 安装 Kokoro 依赖时（应用内「安装朗读」或 `bootstrap_env.ps1 -Component tts`）会向便携 `runtime/python`（或 `setup-tts.ps1` 的 `.venv-tts`）安装 `kokoro==0.9.4` / `misaki==0.9.4`（用 `--no-deps` 安装，避免改动 torch/transformers）以及 `spacy`、`cn2an`、`jieba`、`pypinyin`、`pypinyin-dict`、`ordered-set`、`num2words`、`loguru`、`addict`、`espeakng-loader`、`phonemizer-fork` 等纯 Python 包；装好后朗读边车会自动重启并用新的 Python 加载 Kokoro 模型。
- 朗读抓取选中文本依赖前台应用支持 Ctrl+C 复制（常见文本框/浏览器/编辑器均支持）；抓不到时自动回退朗读当前剪贴板文本。
- 朗读首段仍需等待约 2–3 秒（CosyVoice2 流式合成固有延迟）再接 1.5 秒预缓冲（若首段合成已超过 1.5 秒则直接缓存就绪后出声，最长多等约 1–2 秒）；长文本按句切片后边合成并播，播放端有低水位暂停/恢复机制避免欠载爆音或随机断音，但 CosyVoice2 长文在 >1.2× 倍率下合成速度可能跟不上播放，仍会出现可感知的短暂等待（等待缓存回充）；播放倍率通过线性重采样实现，0.5×/1.5× 等极端档位音高会随倍率升降（不做音高校正）；Kokoro 合成远快于播放，无此问题。
- 音色预设/自定义属于 CosyVoice2 instruct2 自然语言风格控制，不是固定声库，同一描述每次音色可能有细微浮动；自定义描述为空时自动回退默认音色。

## 致谢与协议

- 语音识别模型：[Qwen3-ASR](https://github.com/QwenLM/Qwen3-ASR)（ModelScope: `Qwen/Qwen3-ASR-1.7B` / `Qwen/Qwen3-ASR-0.6B`）。
- 轻量语音合成：[Kokoro-82M-v1.1-zh](https://huggingface.co/hexgrad/Kokoro-82M-v1.1-zh)（ModelScope: `hexgrad/Kokoro-82M-v1.1-zh`）；流式朗读：[CosyVoice2-0.5B](https://www.modelscope.cn/models/iic/CosyVoice2-0.5B)。
- Rust：`eframe`/`egui`、`cpal`、`serde`/`serde_json`、`base64`、`rfd`、`winresource`。
- Python：`qwen-asr`、`transformers`、`torch`、`soundfile`、`soxr`。
- 本项目代码以 [MIT License](LICENSE) 开源；`asr/samples/` 示例音频来自 Qwen3-ASR 官方示例仓库，仅用于测试。
