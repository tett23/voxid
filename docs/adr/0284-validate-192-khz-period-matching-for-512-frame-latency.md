# ADR 0284: 192 kHz の実周期に入力を合わせる512フレーム試行

Status: accepted

## 文脈

[root ADR 0280](0280-measure-512-frame-playback-at-higher-device-rates.md) の比較で、レート変更だけと、96 kHz の実周期に入力を合わせる方式は16 msを超えた。

## 決定

FOSTEX HP-A4 を192 kHz・物理512フレームで動作させる。
Match Output の入力要求と ASRC 目標には、同じ時間幅を48 kHzで表した128フレームを使う。
本決定は本番相当の隔離試行の構成を記録する。

## 確認した結果

負荷ありの各30秒試行で、CoreAudio のサンプル時刻差は p95 9.333 ms と9.540 msだった。
両試行で xrun、リング破棄、録音上の欠落・重複・1 ms 以上の無音は各0件だった。
