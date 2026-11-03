# 全局界面动画

桌面端共用 `apps/desktop/src/motion.rs` 和 `motion/reveal.rs`。常规动画为
500 ms，异步加载内容的渐入为 800 ms，统一使用三次缓出。动画不延迟网络请求、
文件读取或业务动作；请求耗时由实际任务决定。

已接入页面切换、主页卡片、设置开关和选项卡、模态弹窗、项目菜单、原生下拉菜单及
工具提示，以及项目/会话条目、聊天消息、下载目录、资源详情、附件菜单/预览、
账户详情和离线账户输入区域。

- `motion::surface(content)`：在窗口根节点安装一次，统一处理原生浮层的渐入。
- `motion::reveal(key, content)`：内容首次出现或标识变化时自动渐入。重复渲染同一
  标识保留动画进度和子控件状态，不需要业务消息或额外订阅。
- `motion::reveal_with(key, motion::LOADING_DURATION, content)`：用于异步加载结果。
- `motion::Presence<T>`：保留关闭浮层的展示数据直到淡出结束。业务状态立即关闭，
  淡出期间阻止内容交互；项目菜单通过 `Launcher::update` 统一同步。
- 动态列表使用 `iced::widget::keyed::Column`，并以稳定标识作为键；字符串标识可用
  `motion::identity` 转换。头部插入、过滤或排序时保留既有条目的控件状态。

模态弹窗和项目菜单包含淡入、轻微缩放/位移及关闭淡出。原生下拉菜单和工具提示
由 iced 管理生命周期，统一提供打开渐入，关闭沿用控件自身行为。
独立渐入组件只在动画期间请求重绘；稳定后停止请求动画帧。退出页面与被模态阻挡的
背景保持完整绘制，输入坐标继续按变换后的可见位置换算。

验证：

```powershell
$env:TEMP = "$PWD/target/motion-test-temp"
$env:TMP = $env:TEMP
New-Item -ItemType Directory -Force $env:TEMP | Out-Null
$env:MEMORIA_DATA_DIR = "$env:TEMP/test-profile"
cargo check -p desktop --offline
cargo test -p desktop --offline -- --test-threads=1
$env:MEMORIA_UI_CAPTURE_DIR = "$PWD/target/motion-captures"
cargo test -p desktop --offline capture_global_insertions -- --ignored --test-threads=1
cargo test -p desktop --offline capture_motion -- --ignored --test-threads=1
```
