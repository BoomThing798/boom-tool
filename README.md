<p align="center"><img src="assets/logo.svg" width="76" alt=""></p>

<h1 align="center">Boom 桌面 · Boom Desktop</h1>

<p align="center">用标签格子整理 Windows 桌面，把常用文件和今天的待办放在手边。</p>

启动时默认请求 Windows 管理员权限，以便 Dock 恢复同样以管理员身份运行的窗口。取消主程序的授权提示可继续以普通权限启动。若从资源管理器拖入文件受限，请退出后从普通终端运行 `Boom-Desktop-x64.exe --standard`（免安装版）。

<p align="center">
  <a href="https://github.com/BoomThing798/boom-tool/releases/latest/download/Boom-Desktop-Setup-x64.exe"><strong>下载 Windows x64 安装包</strong></a> ·
  <a href="https://github.com/BoomThing798/boom-tool/releases/latest/download/Boom-Desktop-x64.exe">免安装版</a> ·
  <a href="https://github.com/BoomThing798/boom-tool/releases">更新记录</a> ·
  <a href="docs/guide.md">使用指南</a>
</p>

<p align="center">
  <img src="docs/tabs-list.png" width="29%" alt="标签页与文件列表">
  <img src="docs/todo.png" width="36%" alt="待办事件">
  <img src="docs/monitor.png" width="29%" alt="系统监控">
</p>

## 从第一个格子开始

1. 安装后创建一个格子，例如「工作」。首次启动时桌面保持原样。
2. 拖入快捷方式、文件或文件夹。单击选中，双击打开，右键调出 Windows 菜单。
3. 把一个格子拖到另一个上面即可合并。拖着图标悬停在标签上，切换后松手就能指定位置。

**拖入格子会移动原件。** 如果只想显示现有目录，请使用「映射文件夹」。默认退出时智能恢复个人桌面原件，公共桌面的快捷方式在个人桌面显示副本。可在设置中切换为原位恢复或保留收纳。卸载前可在托盘菜单中选择「还原全部图标」。

## 桌面上的小工具

- **Boom 任务栏**　底部居中 Dock 支持固定应用、切换窗口和访问系统托盘，顶部时钟显示日期和星期。在「设置 → 组件」启用，可选共存或替换模式。默认停用，停用时结束独立进程。

- **格子**　切换图标或文件名列表，自定义图标和配色，双击标签名即可改名。
- **[组件管理](docs/plugins.md)**　独立安装、启停、卸载和更新，支持导入脚本卡片和显示桌面时钟。
- **剪贴板**　按文本、图片或收藏筛选，点击记录再次复制。仅在启用后记录，停用或退出时清空。
- **待办**　按日期、标题和备注组合搜索，给每条事件单独设置提醒。提醒需要应用运行并启用待办组件。
- **系统监控**　查看 CPU 和内存占用。两种组件都可以拖动四边或四角缩放，点击锁固定布局。
- **语言与更新**　默认简体中文，可切换 English。新版本在后台下载并校验，确认安装后自动重启。

## 数据和开发

配置与收纳文件保存在本机 `%LOCALAPPDATA%\BoomTool`。备份前请先从托盘退出应用，再复制整个目录。

项目使用 Rust、Slint 和 SQLite。向 `main` 推送源码和提交说明后，[GitHub Actions](https://github.com/BoomThing798/boom-tool/actions/workflows/release.yml) 自动运行测试、生成版本号并发布 Windows 安装包。

[存储与备份](docs/guide.md#存储与备份) · [本地构建](docs/guide.md#构建和测试) · [自动发版](docs/guide.md#自动发版) · [模块说明](docs/guide.md#模块)
