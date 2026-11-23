# 术语表

本表统一简体中文界面用词，供翻译与后续语言维护引用。专有名词（品牌、服务、协议）及音频技术术语保持原文不译。

## 核心概念

| 英文 | 简体中文 | 说明 |
| --- | --- | --- |
| track | 曲目 | 音乐文件的基本单位；不用「轨道」「歌曲」 |
| album | 专辑 | |
| album artist | 专辑艺术家 | 与曲目艺术家区分 |
| artist | 艺术家 | |
| composer | 作曲者 | |
| genre | 流派 | 不用「类型」「风格」 |
| library | 音乐库 | |
| playlist | 播放列表 | |
| smart playlist | 智能播放列表 | |
| auto playlist | 自动播放列表 | |
| daily recommendation | 今日推荐 | 由 LLM 依据聚合库特征与口味画像生成的真播放列表（内部 `is_mix=1`），与已有的「每日混歌 / mix of the day」区分 |
| folder | 文件夹 | |
| file | 文件 | |
| cover | 封面 | |
| title | 标题 | |
| tag | 标签 | 音频元数据字段 |

## 排序与筛选

| 英文 | 简体中文 | 说明 |
| --- | --- | --- |
| random sort | 随机排序 | 曲目列表的一种排序方式：按固定种子打乱显示顺序，翻页期间保持稳定；与 shuffle（随机播放，作用于播放队列）区分 |

## 播放与队列

| 英文 | 简体中文 | 说明 |
| --- | --- | --- |
| playback | 播放 | 播放行为或设置分组 |
| resume | 续播 | 从上次位置继续 |
| queue | 播放队列 | |
| play next | 下一首播放 | |
| up next | 接下来播放 | |
| mix | 混歌 | 应用生成的混歌列表 |
| favorite | 收藏 | |
| liked | 喜欢 | 与「收藏」区分 |
| listening history | 收听历史 | |
| recently played | 最近播放 | |
| shuffle | 随机播放 | |
| repeat | 循环播放 | |

## 音频与技术

| 英文 | 简体中文 | 说明 |
| --- | --- | --- |
| podcast | 播客 | |
| episode | 单集 | |
| radio | 电台 | |
| station | 电台频道 | |
| import | 导入 | |
| export | 导出 | |
| storage | 存储 | |
| server | 服务器 | |
| output | 输出 | |
| network | 网络 | |
| shortcuts | 快捷键 | |

## 界面通用

| 英文 | 简体中文 | 说明 |
| --- | --- | --- |
| back | 返回 | 与「上一个」区分 |
| next | 下一首 / 下一个 | 视上下文 |
| previous | 上一首 / 上一个 | |
| confirm | 确认 | |
| cancel | 取消 | |
| delete | 删除 | |
| settings | 设置 | |
| offline | 离线 | |
| now playing | 正在播放 | |
| enlarged cover | 放大封面 | |

## 专有名词 / 技术术语（保持原文）

- 品牌与服务：Last.fm · ListenBrainz · Jellyfin · Navidrome · Subsonic · TrueNAS · Synology · Sonos · Deezer · Wikipedia · foobar2000 · VLC · Winamp
- 协议与格式：DLNA · UPnP · RSS · OPML · AAC · MP3 · HLS · FLAC · ALAC · WAV · M3U · M3U8 · DSD · PCM · DoP
- 系统接口：WASAPI · ASIO · ALSA · CoreAudio · PipeWire · IAudioClient3 · MPRIS · SMTC · DAC · hog mode
- 音频功能与技术名：Bit-perfect · Replay Gain · Native DSD · Exclusive mode · Shared mode · Low latency · Sample rate · Bit depth · Resampling · Blackman-Harris
- 音质档位：CD quality · Lossless · High resolution · Lossy · Hi-Res · Studio quality · Beyond CD quality

> 注：`Wikipédia` 是 Wikipedia 的法语拼写，中文界面按专有名词保持 `Wikipedia` 原文。
> 注：`共享`（网络共享 / 分享）、`独占`（动词，接管设备）是普通中文词，不是 `Shared mode` / `Exclusive mode`，不在此列。
