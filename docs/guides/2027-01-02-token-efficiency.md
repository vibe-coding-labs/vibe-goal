# 省 token 的三条硬规则、100k 上下文阈值与交付链接规范

本文记录 2027-01-02 这一轮「在不打折效果的前提下省 token」的实测归因、落进提示与代码里的规则，以及同时定下的交付链接规范。所有数字都可以用下面「怎么复核」里的命令重新算一遍。

## 一句话结论

token 成本 ≈ 模型往返次数 × 每往返上下文长度，而每往返上下文里约 96% 是 cache_read（每轮都要重新读一遍的已有上下文）。所以要省 token，先砍往返次数（把互不依赖的查证/编辑合并到同一轮），再砍单轮上下文（先 grep 定位再局部 Read、禁止整文件 dump），最后才是把自动压缩的触发阈值从 150k 降到 100k 让上下文别在高位徘徊。

## 实测数据（本机全部会话）

统计口径：本机所有 Claude Code 会话的 transcript（含所有项目），按 `message.id` 去重后的 assistant 往返。

| 指标 | 数值 |
|---|---|
| token 合计 | 约 3.81 亿（`vibe-goal insights` 聚合，109 个 goal） |
| cache_read 占全部 token | 约 96% |
| 平均每往返上下文 | 约 83k tokens（本仓库会话约 82.8k） |
| 每往返上下文中位数 / p90 | 82.4k / 111.5k |
| 超过 100k 的往返占比 | 约 26% |
| 超过 150k 的往返占比 | 不到 1% |
| 平均每往返工具调用 | 0.50 ~ 0.60 个 |

两个直接结论：

1. **往返太碎**。平均一轮只发 0.5~0.6 个工具调用，说明「读一次文件、看一眼输出、再读一次」这种串行往返占了大头；同一轮里发 3~4 个互不依赖的调用，往返次数能直接降到三分之一。
2. **上下文越高、cache_read 越贵**。cache_read 占了 96%，意味着输出 token 本身很省，钱几乎全花在「每轮重新读一遍前面的内容」。单轮上下文从 80k 涨到 150k，往返数不变就要多付近一倍。

## 三条硬规则（已写进续跑提示、斜杠命令与 help）

规则常量是 `src/goal.rs` 里的 `TOKEN_RULES_SHORT`，同时出现在每轮注入的紧凑提示（≤1000 字符）、每会话注入一次的完整续跑提示、`/vibe-goal` 斜杠命令正文与 `help`：

1. **一轮内把互不依赖的查证/编辑批量发出**，别一件事一次往返。
2. **禁止整文件 dump / 整篇 cat**：先 `grep -n` 定位，再 Read 局部或 `head`/`tail`；大输出只看尾部/关键行。
3. **同一文件别反复整篇读写**，改完一次跑全量测试（`cargo test` 一次跑完 unit + 集成测试，而不是每个单测一次往返）。

配套的度量也一起做了：goal state 里每个任务记 `model_calls`（去重后的 assistant 往返数）、`tool_calls`、`context_sum_tokens`，`status`/`audit`/`insights` 会输出「往返 N 次 / 工具 M 次 / 每往返工具 X 个 / 每往返平均上下文 Y tokens」，并给出「tools_per_call < 1.5」的低批量提示与「每往返上下文最重」排行。这样改动前后能直接对比，而不是凭感觉说「好像省了」。

## 上下文阈值 150k → 100k

代码在 `src/goal.rs` 的 `ROTATE_CONTEXT_TOKENS`，配置在 `src/config.rs` 的 `auto_compact_window`，两者都从 150000 改成 100000。取值依据就是上面的分布：均值 83k、p90 111k，绝大多数高成本往返都堆在 100k~150k 这段区间；把压缩点提前到 100k，等于在该段区间还没开始付费时就换新会话，代价是压缩次数略多，但每次压缩本身也要一次完整上下文往返——所以阈值不能下探到均值以下，100k 是「覆盖中位数、截掉 p90 之后长尾」的位置。

边界行为不变：`rotate_needed(0, 99_999)` 为假、`rotate_needed(0, 100_000)` 为真，单测锁住这条线，环境变量 `VIBE_GOAL_ROTATE_CONTEXT_TOKENS` 覆盖仍然有效。

## 交付链接：一律绝对 URL 或绝对路径

用户是远程 SSH 登录，看不到本机路径，因此交付里只写相对路径等于没给。规则落在四处同一措辞（紧凑常量 `LINK_RULE_SHORT`、完整续跑提示、`/vibe-goal` 斜杠命令、`help`），并在交付报告末尾多出一段：

- 仓库文件：`https://github.com/<org>/<repo>/blob/<branch>/<path>`，由 `web_root_from_remote`（把 https / ssh / scp 三种 git remote 写法都规整成 `https://host/org/repo`）加 `repo_absolute_url`（origin remote + 当前分支）推导，推不出时退回 `<org>/<repo>/blob/main` 占位。
- 本机服务：`http://<IP>:<端口>`，只用局域网地址，不用 `0.0.0.0`。
- 本机文件：`/home/...` 全路径。
- 禁止：只写 `docs/xxx.md` 这类相对路径、仓库内相对链接；交付前用 `gh api repos/<org>/<repo>/contents/<path>` 核对远端确实有该文件。

文档落盘时 `docs_placement_lines` 也会带一句「本件的仓库内相对路径本轮不算交付」，并优先按当前目录的 git remote 推导出本仓库的绝对链接示例。

## 怎么复核

```bash
cd ~/github/vibe-coding-labs/vibe-goal
cargo test                       # 140 unit + 3 docs_layout + 3 public_hygiene
cargo fmt --check
./target/debug/vibe-goal status  # 看每任务的往返数/工具数/每往返平均上下文
./target/debug/vibe-goal insights
./target/debug/vibe-goal report --print | tail -20   # 末尾应有「### 交付链接」段
```

重算 transcript 归因（cache_read 占比、每往返上下文分布）：

```bash
python3 -I - <<'PY'
import json,glob
p='/home/cc11001100/.claude/projects/'
tot={};ctxs=[];calls=tools=0;seen=set()
for f in glob.glob(p+'*/*.jsonl'):
    for line in open(f,encoding='utf-8',errors='replace'):
        try: d=json.loads(line)
        except Exception: continue
        m=d.get('message') or {}
        u=m.get('usage')
        if not isinstance(u,dict): continue
        for k in u:
            if k.endswith('_tokens'): tot[k]=tot.get(k,0)+int(u.get(k) or 0)
        if m.get('role')!='assistant' or m.get('id') in seen: continue
        seen.add(m.get('id')); calls+=1
        tools+=sum(1 for b in (m.get('content') or []) if isinstance(b,dict) and b.get('type')=='tool_use')
        c=int(u.get('input_tokens') or 0)+int(u.get('cache_read_input_tokens') or 0)+int(u.get('cache_creation_input_tokens') or 0)
        if c: ctxs.append(c)
ctxs.sort(); n=len(ctxs)
print('cache_read 占比 %.1f%%'%(100*tot.get('cache_read_input_tokens',0)/sum(tot.values())))
print('往返 %d 工具 %d 每往返工具 %.2f 平均上下文 %d 中位 %d p90 %d'%(calls,tools,tools/max(calls,1),sum(ctxs)/n,ctxs[n//2],ctxs[int(n*.9)]))
PY
```

## 遗留风险

- 三条规则是提示层的软约束，模型仍可能不照做；真正的刹车是 100k 自动压缩加 `status`/`insights` 的可见度量，需要持续看「每往返工具数」是否回升。
- cache_read 占比高本身不是坏事（说明缓存命中率高），本文的靶子是「往返 × 上下文」这个乘积，而不是缓存机制。
