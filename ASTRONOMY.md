# 天空中的日月

`astronomy.py` 只接受配置城市的经纬度、Unix UTC 秒和 IANA 时区；不读取设备定位，不联网，不保存用户数据。日月位置、照明比例和月相在主机本地计算。

算法移植自官方 [SunCalc 固定版本 aca7c1c](https://github.com/mourner/suncalc/blob/aca7c1cbff4b40820c2c42579ea57d24a6f08be9/index.js)，日期 2026-11-05。采用 Meeus 第25章太阳坐标、第47章完整月球周期表、第48章照明计算，包含 TT/UT 时间差、月球视差和标准大气折射。许可证为 **BSD-2-Clause**，不是 MIT；完整版权与分发条件在 [licenses/suncalc-BSD-2-Clause.txt](licenses/suncalc-BSD-2-Clause.txt)。

```python
sky_state(timestamp, latitude, longitude, timezone_name="UTC")
```

- `sun`：视高度 `altitude_deg`、几何高度 `geometric_altitude_deg`、方位角 `azimuth_deg`、上缘是否在地平线上 `above_horizon`、日出／日落／民用晨昏／太阳中天的 Unix UTC 时刻。事件依据城市的本地民用日期选择；跨午夜和夏令时不会因 Mac 的时区而改变日期。
- `moon`：视高度、方位、距离、地平线上缘可见性、`phase`、`illuminated_fraction`、`waxing`、月相名，以及明亮边缘方向。月亮可能白天升起或夜间已经落下；不应仅凭夜间模式强行显示月亮。
- `day_band`：根据太阳几何高度分为 `day`、`civil_twilight`、`nautical_twilight`、`astronomical_twilight`、`night`，分别使用 −0.833°、−6°、−12°、−18°边界。

所有角度都是度。方位从北顺时针：北0°、东90°、南180°、西270°。`phase` 从0新月、0.25上弦、0.5满月、0.75下弦走向1新月；`illuminated_fraction` 是实际可见亮面比例，不等同于 phase。月相名是便于阅读的近似类别，确切相位仍使用连续数值。

`bright_limb_tilt_deg = illumination_angle_deg - parallactic_angle_deg`，规范至 −180°…180°。零度朝天顶，正角朝天球东侧。在东左／西右的简化天空中，平面坐标 u向右、v向上时，光方向是 `(-sin(tilt), cos(tilt))`。武汉 2026-10-18 20:00 +08 的近上弦月对应约 −125.285°，亮侧朝右下，与西方低处的太阳一致。屏幕仍是日月方位的简化二维投影，不是罗盘或相机取景。

支持1900年至2150年；无效时间、经纬度或时区会明确报错。极昼／极夜的日出和日落为 `None`，用 `polar_day`／`polar_night` 表示，不返回 NaN 或虚构升落时刻。

验证使用官方仓库提供的独立 JPL Horizons／USNO 数据子集，来源保留在 `fixtures/astronomy-reference.json`。当前9项测试覆盖64个日月位置（所选样本角距误差小于0.25°）、8个照明／距离参考、60个太阳升落／晨昏时刻（小于1分钟）、8个命名月相时刻（小于2分钟）、亮面朝向、本地日界、夏令时与极区。它们不是全球所有日期的误差保证；地形、实际大气与遮挡也会改变肉眼所见的升落时刻。

```sh
python3 -m unittest test_astronomy -q
```
