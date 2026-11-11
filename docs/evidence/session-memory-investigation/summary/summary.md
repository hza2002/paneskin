# Session-memory run summary

Generated from raw JSONL. RSS in MiB; footprint in MiB; IOAccelerator/MALLOC in MiB. Deltas are against each run's first `base`/`ten_empty` snapshot.

## storage-924-1793458757
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 137.6 (0.0) | 202.2 (0.0) |  |  /  | True |
| ready | 137.6 (0.0) | 202.2 (0.0) |  |  /  | True |
| base | 137.6 (0.0) | 202.2 (0.0) | 107.0 |  /  | True |
| anim_2slots_1_selected | 152.5 (14.8) | 215.5 (13.4) | 110.1 | 5.8 / 7.2 | True |
| anim_slot2_selected | 152.5 (14.8) | 215.5 (13.4) | 110.1 | 5.8 / 7.2 | True |
| anim_slot1_selected | 152.5 (14.8) | 215.5 (13.4) | 110.1 | 5.8 / 7.2 | True |
| anim_placement_removed | 152.5 (14.8) | 215.5 (13.4) | 110.1 | 5.8 / 7.2 | True |
| anim_placement_restored | 152.5 (14.9) | 215.5 (13.4) | 110.1 | 5.8 / 7.2 | True |
| anim_deleted | 149.4 (11.8) | 212.7 (10.5) | 107.0 |  / 14.4 | True |
| static | 152.5 (14.9) | 215.5 (13.4) | 110.1 | 2.9 / 10.1 | True |
| static_deleted | 149.5 (11.8) | 212.7 (10.5) | 107.0 |  / 14.4 | True |

ghostty CPU median/max=0.4/3.7%; host CPU median/max=0.0/0.4%

## storage-1848-1793458822
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 136.0 (0.0) | 195.5 (0.0) |  |  /  | True |
| ready | 136.0 (0.0) | 195.5 (0.0) |  |  /  | True |
| base | 136.0 (0.0) | 195.5 (0.0) | 106.9 |  /  | True |
| anim_2slots_1_selected | 194.0 (58.1) | 250.8 (55.3) | 118.8 | 23.0 / 28.7 | True |
| anim_slot2_selected | 194.0 (58.1) | 250.8 (55.3) | 118.8 | 23.0 / 28.7 | True |
| anim_slot1_selected | 194.0 (58.1) | 250.8 (55.3) | 118.8 | 23.0 / 28.7 | True |
| anim_placement_removed | 194.0 (58.1) | 250.8 (55.3) | 118.8 | 23.0 / 28.7 | True |
| anim_placement_restored | 194.0 (58.1) | 250.8 (55.3) | 118.8 | 23.0 / 28.7 | True |
| anim_deleted | 182.1 (46.1) | 239.4 (43.9) | 106.9 |  / 57.4 | True |
| static | 194.0 (58.0) | 250.8 (55.3) | 118.8 | 11.5 / 40.2 | True |
| static_deleted | 170.6 (34.6) | 223.2 (27.7) | 106.9 |  / 40.2 | True |

ghostty CPU median/max=0.4/5.5%; host CPU median/max=0.0/0.6%

## background-924-1793458900
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 136.0 (0.0) | 195.5 (0.0) |  |  /  | True |
| ready | 136.0 (0.0) | 195.5 (0.0) |  |  /  | True |
| base | 136.0 (0.0) | 195.5 (0.0) | 104.3 |  /  | True |
| anim_upload_only | 147.7 (11.7) | 206.9 (11.4) | 104.3 | 5.8 / 7.2 | True |
| anim_placed | 150.8 (14.8) | 209.8 (14.3) | 107.4 | 5.8 / 7.2 | True |
| anim_placement_removed | 150.8 (14.8) | 209.8 (14.3) | 107.4 | 5.8 / 7.2 | True |
| anim_deleted | 147.7 (11.7) | 206.9 (11.4) | 104.3 |  / 14.4 | True |
| hidden_1 | 147.8 (11.8) | 206.9 (11.4) | 104.3 | 5.8 / 7.2 | True |
| hidden_2 | 153.6 (17.6) | 211.7 (16.2) |  |  /  | True |
| hidden_3 | 159.4 (23.3) | 217.4 (21.9) |  |  /  | True |
| hidden_4 | 165.2 (29.1) | 223.2 (27.7) |  |  /  | True |
| hidden_5 | 170.9 (34.9) | 228.9 (33.4) | 104.3 | 28.8 / 7.2 | True |
| hidden_deleted | 170.9 (34.9) | 228.9 (33.4) | 104.3 |  / 43.1 | True |
| static_upload_only | 171.0 (35.0) | 228.9 (33.4) | 104.3 | 2.9 / 38.8 | True |
| static_deleted | 171.0 (34.9) | 228.9 (33.4) |  |  /  | True |

ghostty CPU median/max=0.4/7.1%; host CPU median/max=0.0/0.8%

## background-1848-1793458972
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 135.0 (0.0) | 194.5 (0.0) |  |  /  | True |
| ready | 135.0 (0.0) | 194.5 (0.0) |  |  /  | True |
| base | 135.0 (0.0) | 194.5 (0.0) | 106.9 |  /  | True |
| anim_upload_only | 181.1 (46.1) | 238.4 (43.9) | 106.9 | 23.0 / 28.7 | True |
| anim_placed | 193.1 (58.1) | 248.9 (54.4) | 118.8 | 23.0 / 28.7 | True |
| anim_placement_removed | 193.1 (58.1) | 248.9 (54.4) | 118.8 | 23.0 / 28.7 | True |
| anim_deleted | 181.2 (46.2) | 238.4 (43.9) | 106.9 |  / 57.4 | True |
| hidden_1 | 181.2 (46.2) | 238.4 (43.9) | 106.9 | 23.0 / 28.7 | True |
| hidden_2 | 204.1 (69.1) | 260.4 (65.8) |  |  /  | True |
| hidden_3 | 227.1 (92.1) | 282.3 (87.7) |  |  /  | True |
| hidden_4 | 250.1 (115.1) | 304.2 (109.7) |  |  /  | True |
| hidden_5 | 273.1 (138.1) | 326.2 (131.6) | 106.9 | 114.8 / 28.7 | True |
| hidden_deleted | 273.1 (138.1) | 326.2 (131.6) | 106.9 |  / 172.2 | True |
| static_upload_only | 273.2 (138.2) | 326.2 (131.6) | 106.9 | 11.5 / 155.0 | True |
| static_deleted | 273.1 (138.1) | 326.2 (131.6) |  |  /  | True |

ghostty CPU median/max=0.4/11.2%; host CPU median/max=0.0/1.3%

## ten-retain-1793459105
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 134.2 (0.3) | 193.6 (0.0) |  |  /  | True |
| ready | 134.3 (0.3) | 193.6 (0.0) |  |  /  | True |
| ten_empty | 134.0 (0.0) | 193.6 (0.0) | 106.9 |  /  | True |
| ten_loaded_1visible | 203.5 (69.5) | 259.4 (65.8) | 110.3 | 57.5 / 7.2 | True |
| ten_hidden_retained_60s | 208.8 (74.8) | 270.8 (77.2) | 110.0 | 57.5 / 7.2 | True |
| window_1 | 209.1 (75.2) | 270.8 (77.2) |  |  /  | True |
| ten_switch_to_w1_retained | 219.0 (85.0) | 268.0 (74.4) | 113.3 | 57.5 / 7.2 | True |
| ten_hidden_pane_delete_reached | 215.9 (81.9) | 265.1 (71.5) | 110.2 | 51.8 / 14.4 | True |

ghostty CPU median/max=0.4/26.5%; host CPU median/max=0.0/0.7%

## ten-release-1793459209
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 136.5 (0.3) | 195.5 (0.0) |  |  /  | True |
| ready | 136.5 (0.3) | 195.5 (0.0) |  |  /  | True |
| ten_empty | 136.2 (0.0) | 195.5 (0.0) | 106.9 |  /  | True |
| ten_loaded_1visible | 205.0 (68.8) | 261.3 (65.8) | 110.3 | 57.5 / 7.2 | True |
| ten_hidden_released | 205.0 (68.8) | 261.3 (65.8) | 110.3 | 5.8 / 71.9 | True |
| ten_hidden_released_60s | 204.9 (68.8) | 261.3 (65.8) | 110.3 | 5.8 / 71.9 | True |

ghostty CPU median/max=0.3/30.8%; host CPU median/max=0.0/0.6%

## ten-seen-retain-1793459744
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 137.2 (0.4) | 201.2 (0.0) |  |  /  | False |
| ready | 137.2 (0.4) | 201.2 (0.0) |  |  /  | False |
| ten_empty | 136.9 (0.0) | 201.2 (0.0) | 107.0 |  /  | False |
| window_0 | 236.7 (99.8) | 291.8 (90.6) |  |  /  | False |
| window_1 | 152.4 (15.5) | 215.5 (14.3) |  |  /  | False |
| window_2 | 161.5 (24.7) | 224.1 (22.9) |  |  /  | False |
| window_3 | 170.7 (33.8) | 232.7 (31.5) |  |  /  | False |
| window_4 | 180.0 (43.1) | 237.5 (36.2) |  |  /  | False |
| window_5 | 189.4 (52.6) | 247.0 (45.8) |  |  /  | False |
| window_6 | 198.9 (62.0) | 255.6 (54.4) |  |  /  | False |
| window_7 | 208.3 (71.5) | 265.1 (63.9) |  |  /  | False |
| window_8 | 217.7 (80.9) | 273.7 (72.5) |  |  /  | False |
| window_9 | 227.2 (90.3) | 283.2 (82.0) |  |  /  | False |
| all_seen_hidden_retained | 236.7 (99.8) | 291.8 (90.6) | 140.8 | 57.5 / 7.2 | False |
| all_seen_hidden_retained_60s | 236.7 (99.8) | 291.8 (90.6) | 140.8 | 57.5 / 7.2 | False |

ghostty CPU median/max=0.5/20.7%; host CPU median/max=0.0/0.7%

## ten-seen-release-1793459846
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 137.0 (0.3) | 201.2 (0.0) |  |  /  | False |
| ready | 137.0 (0.3) | 201.2 (0.0) |  |  /  | False |
| ten_empty | 136.7 (0.0) | 201.2 (0.0) | 107.0 |  /  | False |
| window_0 | 236.7 (100.0) | 294.7 (93.5) |  |  /  | False |
| window_1 | 152.2 (15.5) | 215.5 (14.3) |  |  /  | False |
| window_2 | 161.4 (24.7) | 224.1 (22.9) |  |  /  | False |
| window_3 | 170.5 (33.8) | 232.7 (31.5) |  |  /  | False |
| window_4 | 179.7 (43.0) | 237.5 (36.2) |  |  /  | False |
| window_5 | 189.2 (52.5) | 247.0 (45.8) |  |  /  | False |
| window_6 | 198.7 (62.0) | 255.6 (54.4) |  |  /  | False |
| window_7 | 208.2 (71.5) | 265.1 (63.9) |  |  /  | False |
| window_8 | 217.7 (81.0) | 274.7 (73.4) |  |  /  | False |
| window_9 | 227.2 (90.5) | 283.2 (82.0) |  |  /  | False |
| all_seen_hidden_retained | 236.6 (99.9) | 291.8 (90.6) | 140.8 | 57.5 / 7.2 | False |
| all_seen_hidden_released | 206.2 (69.5) | 263.2 (62.0) | 110.4 | 5.8 / 71.9 | False |
| all_seen_hidden_released_60s | 206.2 (69.5) | 263.2 (62.0) | 110.4 | 5.8 / 71.9 | False |

ghostty CPU median/max=0.5/21.4%; host CPU median/max=0.0/0.5%

## play-924-30fps-60s-1793459334
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 133.8 (0.0) | 192.6 (0.0) |  |  /  | True |
| ready | 133.8 (0.0) | 192.6 (0.0) |  |  /  | True |
| base | 133.8 (0.0) | 192.6 (0.0) | 106.9 |  /  | True |
| loaded | 148.5 (14.8) | 206.9 (14.3) | 110.0 | 5.8 / 7.2 | True |
| play_10s | 154.4 (20.6) | 212.7 (20.0) |  |  /  | True |
| play_30s | 154.5 (20.7) | 212.7 (20.0) |  |  /  | True |
| play_end | 148.9 (15.2) | 212.7 (20.0) | 110.0 | 5.8 / 14.4 | True |
| paused | 148.9 (15.2) | 212.7 (20.0) |  |  /  | True |
| placement_removed | 148.9 (15.2) | 212.7 (20.0) |  |  /  | True |
| deleted | 145.8 (12.1) | 209.8 (17.2) | 106.9 |  / 21.6 | True |

play: sent=1800 dropped=0 png_bytes=72702507 max_late_us=14808

ghostty CPU median/max=22.8/33.7%; host CPU median/max=1.8/5.1%

## play-924-60fps-60s-1793459579
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 136.2 (0.0) | 200.3 (0.0) |  |  /  | False |
| ready | 136.2 (0.0) | 200.3 (0.0) |  |  /  | False |
| base | 136.2 (0.0) | 200.3 (0.0) | 107.0 |  /  | False |
| loaded | 151.0 (14.8) | 214.6 (14.3) | 110.1 | 5.8 / 7.2 | False |
| play_10s | 159.2 (23.0) | 220.3 (20.0) |  |  /  | False |
| play_30s | 156.9 (20.6) | 220.3 (20.0) |  |  /  | False |
| play_end | 157.3 (21.1) | 220.3 (20.0) | 110.1 | 5.8 / 14.4 | False |
| paused | 157.3 (21.1) | 220.3 (20.0) |  |  /  | False |
| placement_removed | 157.4 (21.2) | 220.3 (20.0) |  |  /  | False |
| deleted | 154.2 (18.0) | 217.4 (17.2) | 107.0 |  / 21.6 | False |

play: sent=3600 dropped=0 png_bytes=149991356 max_late_us=4167

ghostty CPU median/max=35.2/48.3%; host CPU median/max=3.4/7.3%

## play-1848-30fps-60s-1793459433
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 135.3 (0.0) | 194.5 (0.0) |  |  /  | True |
| ready | 135.3 (0.0) | 194.5 (0.0) |  |  /  | True |
| base | 135.3 (0.0) | 194.5 (0.0) | 106.9 |  /  | True |
| loaded | 194.7 (59.4) | 250.8 (56.3) | 118.8 | 23.0 / 28.7 | True |
| play_10s | 193.7 (58.4) | 279.4 (84.9) |  |  /  | True |
| play_30s | 200.7 (65.4) | 280.4 (85.8) |  |  /  | True |
| play_end | 181.3 (46.0) | 252.7 (58.2) | 118.8 | 23.0 / 28.7 | True |
| paused | 181.3 (46.0) | 252.7 (58.2) |  |  /  | True |
| placement_removed | 181.1 (45.8) | 252.7 (58.2) |  |  /  | True |
| deleted | 169.1 (33.8) | 241.3 (46.7) | 106.9 |  / 57.4 | True |

play: sent=1799 dropped=1 png_bytes=149483900 max_late_us=38345

ghostty CPU median/max=41.4/70.5%; host CPU median/max=2.7/8.4%

## play-1848-60fps-15s-1793459682
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 137.1 (0.0) | 201.2 (0.0) |  |  /  | False |
| ready | 137.1 (0.0) | 201.2 (0.0) |  |  /  | False |
| base | 137.1 (0.0) | 201.2 (0.0) | 107.0 |  /  | False |
| loaded | 195.2 (58.0) | 256.5 (55.3) | 119.0 | 23.0 / 28.7 | False |
| play_mid | 218.2 (81.0) | 285.1 (83.9) |  |  /  | False |
| play_late | 218.2 (81.0) | 278.5 (77.2) |  |  /  | False |
| play_end | 218.2 (81.0) | 278.5 (77.2) | 119.0 | 23.0 / 57.4 | False |
| paused | 218.2 (81.0) | 278.5 (77.2) |  |  /  | False |
| placement_removed | 218.1 (81.0) | 278.5 (77.2) |  |  /  | False |
| deleted | 206.2 (69.0) | 267.0 (65.8) | 107.0 |  / 86.1 | False |

play: sent=900 dropped=0 png_bytes=75484580 max_late_us=4009

ghostty CPU median/max=0.7/107.1%; host CPU median/max=0.0/13.5%

## cycles-retain-1793459975
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 137.0 (0.0) | 201.2 (0.0) |  |  /  | False |
| ready | 137.0 (0.0) | 201.2 (0.0) |  |  /  | False |
| base | 137.0 (0.0) | 201.2 (0.0) | 107.0 |  /  | False |
| loaded | 151.8 (14.8) | 215.5 (14.3) | 110.1 | 5.8 / 7.2 | False |
| fast_10 | 151.8 (14.7) | 214.6 (13.4) |  |  /  | False |
| fast_20 | 151.8 (14.7) | 214.6 (13.4) |  |  /  | False |
| fast_30 | 151.8 (14.7) | 214.6 (13.4) | 110.1 | 5.8 / 7.2 | False |
| after_dwell5 | 151.8 (14.7) | 214.6 (13.4) | 110.1 | 5.8 / 7.2 | False |
| after_dwell30 | 151.7 (14.7) | 214.6 (13.4) | 110.1 | 5.8 / 7.2 | False |
| cycles_end | 151.7 (14.7) | 214.6 (13.4) | 110.1 | 5.8 / 7.2 | False |

ghostty CPU median/max=0.4/4.8%; host CPU median/max=0.0/0.4%
cycles: `{"fast": {"count": 30, "restore_command_ms_median": 10.344, "restore_command_ms_min": 4.65, "restore_command_ms_max": 11.053}, "dwell5": {"count": 3, "restore_command_ms_median": 6.438, "restore_command_ms_min": 5.446, "restore_command_ms_max": 10.398}, "dwell30": {"count": 3, "restore_command_ms_median": 4.02, "restore_command_ms_min": 1.464, "restore_command_ms_max": 10.521}}`

## cycles-release-1793460116
mode=tmux panes=1 hosts=1 geometry=111

| snapshot | ghost RSS MiB (d) | footprint MiB (d) | IOAccel MiB | MALLOC_LARGE act/empty MiB | front |
|---|---:|---:|---:|---:|---|
| ready_pre_baseline | 138.4 (0.0) | 202.2 (0.0) |  |  /  | False |
| ready | 138.4 (0.0) | 202.2 (0.0) |  |  /  | False |
| base | 138.4 (0.0) | 202.2 (0.0) | 107.0 |  /  | False |
| loaded | 153.3 (14.9) | 216.5 (14.3) | 110.1 | 5.8 / 7.2 | False |
| fast_10 | 153.3 (14.9) | 216.5 (14.3) |  |  /  | False |
| fast_20 | 153.3 (14.9) | 216.5 (14.3) |  |  /  | False |
| fast_30 | 153.3 (14.9) | 216.5 (14.3) | 110.1 | 5.8 / 7.2 | False |
| after_dwell5 | 153.3 (14.9) | 216.5 (14.3) | 110.1 | 5.8 / 7.2 | False |
| after_dwell30 | 145.0 (6.5) | 65.8 (-136.4) | 8.1 | 5.8 / 7.2 | False |
| cycles_end | 145.0 (6.5) | 65.8 (-136.4) | 8.1 | 5.8 / 7.2 | False |

ghostty CPU median/max=0.0/6.4%; host CPU median/max=0.0/0.9%
cycles: `{"fast": {"count": 30, "restore_command_ms_median": 12.638, "restore_command_ms_min": 5.841, "restore_command_ms_max": 27.952}, "dwell5": {"count": 3, "restore_command_ms_median": 11.508, "restore_command_ms_min": 9.843, "restore_command_ms_max": 13.925}, "dwell30": {"count": 3, "restore_command_ms_median": 13.102, "restore_command_ms_min": 5.646, "restore_command_ms_max": 14.676}}`
