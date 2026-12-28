# Rented machines

Fusion can rent machines from your cloud account when work is waiting, use them as your nodes, and stop them when
they have nothing to do. You set up a **pool** of machines. Then a sandbox that asks for `pool:<id>` gets a machine
from that pool, and Fusion starts one if none has room. A **Transcribe (whisper)** node can use a pool of GPU
machines the same way: see [GPU pools](#gpu-pools).

This is part of the serverless track (ADR-106). It's off until you make a pool. With no pool, Fusion rents nothing
and nothing here runs.

## What you need

- A provider plugin with a `compute/machine` node. For AWS this is the `aws` plugin's **machine** node, which
  starts EC2 instances. In Settings › Plugins › AWS, set:
  - the keys and the region;
  - **Rented machines: image**: an Ubuntu 24.04 AMI id in that region;
  - **Rented machines: security group**: one that lets in TCP 8790 and UDP 4242 only (Fusion's link and its mesh);
  - **Rented machines: subnet** (optional; empty means the default VPC);
  - **Rented machines: price an hour**: the instance type's price from AWS's EC2 pricing page. Fusion checks your
    budgets with this number; it doesn't guess one.
  - The keys need `ec2:RunInstances`, `ec2:DescribeInstances`, `ec2:TerminateInstances` and `ec2:CreateTags`.
- A machine type that can run sandboxes. Sandboxes are microVMs, and they need KVM on the machine:
  - On AWS, these are the nested-virtualization types (C8i, M8i, R8i and a few more) and `.metal` types.
  - The GPU types (g5, g6) have no KVM, so they can't run sandboxes. Fargate has neither GPUs nor KVM.
- A Fusion build the machine can download: a Linux x86_64 build with the sandbox, on an https address, plus its
  SHA-256. If you leave the address empty, Fusion uses the latest public release. While Fusion's releases are
  private, put the build somewhere the machine can reach, such as a time-limited S3 link.
- The mesh turned on (Settings › Mesh). A rented machine joins it by itself, and sandboxes reach the machine only
  over the mesh.

## Make a pool

1. Go to Workflows › Sandboxes › **Rented machines**.
2. Press **Add a pool**.
3. Fill in the pool:

| Field | What it does |
|---|---|
| Id | The name that picks the pool, as `pool:<id>` (in Run on pickers, `run_on` and the chat's sandbox place). |
| Plugin | The plugin that rents the machines: `aws` (EC2, for sandboxes) or `lambda` (GPUs, for transcription). |
| Machine type | The instance type to ask for. Leave it empty to use the plugin's setting. |
| Kept running | How many machines stay on even when idle. 0 means an idle pool costs nothing. |
| Most at once | The most machines the pool runs at the same time. |
| Runs per machine | How many runs share one machine. On a GPU machine, transcriptions sent to it at the same time still run one after another, so 1 is right there. |
| Stop when idle | A machine with nothing to do for this many minutes is stopped. |
| Stop after | Every machine stops after this many hours, busy or not. The machine also turns itself off after that long, even if your Fusion is off. |
| Starting a machine | **Asks me each time** (the default): every start waits for your approval. **Allowed without asking**: starts need no approval, until the date you set (empty: until you change it). Either way, starts must fit your AI budgets. |
| Use my own machines first | On by default. A run goes to one of your own machines (Settings › Nodes) that runs sandboxes and has room, and a machine is rented only when none has. **Runs at once on each of my machines** says how many runs of the pools one of your machines takes (1 by default, since it has its own work). |
| Spot machines | Ask for spot machines: cheaper, but the provider can take one back at any time. With AWS, the price you set is the most a spot machine may cost. |

4. Press **Save**.
5. Press **Check the plugin's settings**. This checks your keys and region without spending anything.

![Settings › Sandboxes › Rented machines: a pool named burst that rents up to three m8i.xlarge machines from AWS, four sandboxes each, stopped after 10 idle minutes or 4 hours, and asking you before each start](../screenshots/brochure/pools.jpg)

## Use it

Wherever you can pick where something runs, pick the pool. This works for the chat's shell, a workflow's command or
agent, OpenRefine, Label Studio and speech training. The first run waits while a machine starts, downloads Fusion and
joins, which usually takes a few minutes. Later runs use a machine that's already running, if it has room.

With **Use my own machines first** on, your own nodes are tried before anything is rented: a run that fits on one
of them costs nothing, and the pool's log says "runs on your own machine".

## GPU pools

The built-in **Transcribe (whisper)** node can run on another machine's GPU: one of your own nodes, or a rented one.
It's the only GPU step that can, so far. Transcription outside flows stays on this computer.

On the canvas, open the node and set **Run on**:

- **This computer** (the default). Nothing changes for a flow that doesn't set it.
- **One of your nodes.** It does the work with its own build of Fusion.
- **A pool.** With **Use my own machines first** on, a node of yours with a GPU is tried first. A machine is rented
  only when none has room.

If the link drops for a moment, Fusion connects again and the work goes on. If the provider takes a spot machine
back, the run starts again on another one, up to 3 tries. A machine that hears nothing from Fusion for 3 minutes
stops the work.

### Rent GPUs from Lambda

AWS's GPU types aren't used here. Lambda Cloud has no spot machines.

1. In Settings › Plugins › **Lambda**, set:
   - the **API key** and the **SSH key name** (Lambda needs one on every instance);
   - **Let the instance end itself when it's done**: on. A Lambda instance that turns itself off may keep costing
     money, so a rented one ends itself through Lambda's API at its hour limit. This puts your API key on the machine.
   - **Rented machines: region**, if it isn't the training region;
   - **Rented machines: firewall ruleset id**: a ruleset in that region that lets in TCP 8790 and UDP 4242. You make
     it in Lambda's console, under Firewall. It can stay empty when your account's global rules let both in.
2. Make a Fusion build that uses the GPU. The public Linux release has no GPU support. On a Linux x86_64 machine
   with NVIDIA's CUDA toolkit and Fusion's source, run `make linux-gpu`. Use the same Ubuntu version as Lambda's
   image, or an older one. Put the file it makes on an https address the machine can download.
3. In Workflows › Sandboxes › **Rented machines**, add a pool: plugin `lambda`, a machine type such as `gpu_1x_a10`,
   one run per machine, and the build's address and SHA-256.
4. Press **Save**, then **Check the plugin's settings**. The check starts nothing and costs nothing.

Then set a Transcribe (whisper) node's **Run on** to the pool. The machine waits for your approval like any other.

### Share the queue over your machines

A Transcribe (whisper) node's **Run on** has two more choices:

- **This computer and my other machines** (`spread`): each file goes to whichever machine is free, this one first, then
  your nodes, the ones with a GPU first. Nothing is rented.
- **My machines, then** a pool (`spread:pool:<id>`): the same, and when more than two files wait for every machine in
  use, the pool starts one more, up to its most machines and within your grant and budget. It stops when it's idle.

A machine that can't be reached is left out for five minutes and its file goes to another one. While Fusion transcribes
your library on this computer, these files go to the others, unless GPU steps may run beside Whisper.

GPU pools were tested with pretend machines only. No real Lambda machine has run one yet.

## Your grant

A pool never rents a machine on its own say-so.

- **Asks me each time.** When work waits and a machine would start, the pool asks you first, through Fusion's cost
  layer: the request waits in **Settings › Costs** with the machine, its price and the most it can cost. Say yes
  (you can raise its cap there) or no. The waiting run waits for your answer, for up to a day. A yes lasts as long
  as Settings › Costs says (a day by default), and machines started under it count against its cap. If you say no,
  the waiting run fails and says so.
- **Allowed without asking.** You grant starts ahead of time, until a date. After that date nothing new starts, and
  waiting runs fail with "your standing grant for this pool has ended" until you renew it.

The pool's card shows "Waiting for your approval" with a link while a request is open.

![The same start waiting in Settings › Costs, with Yes, No and how much to allow, next to this month's costs and a machine metered by the hour](../screenshots/brochure/costs.jpg)

## What machines cost

Every machine has a meter in Settings › Costs from the moment it starts. The meter writes what the machine costs as
it runs, at its hourly price. A machine is stopped when its grant's cap or one of your budgets is reached, and the
pool's log says why. When it's gone, the meter writes its last part.

## Spot machines

Spot machines cost less because the provider can take them back. When that happens:

- the pool's log says "the provider took the spot machine back", and what the machine cost so far is written to your
  AI spend;
- a run that was on it is tried again on another machine of the pool, up to 3 tries in all. A run that failed for any
  other reason isn't tried again;
- if the pool keeps machines running, or work is still waiting, a new machine starts (with your grant, as always).

Use spot for work that can start over, such as a tool run or a batch. For long work that can't restart, use a pool
without spot.

## Costs and limits

- **Before every start,** Fusion asks the plugin for the price. It starts the machine only if the price for the
  pool's whole hour limit fits your AI budgets (Settings › AI spend). If it doesn't fit, the waiting run fails and
  says which budget is in the way.
- **When a machine stops,** what it cost is written to Settings › AI spend, under the source `machines`.
- **If your computer is away,** a rented machine goes on with the steps it was given and keeps their results, locked,
  until your computer is back ([Nodes](nodes.md)). It still stops at its hour limit, and what it hadn't handed over by
  then is done again, so choose **Stop after** with that in mind.
- **If Fusion restarts,** it keeps the machines it already knows about. It stops any other machine that carries
  one of your pools' tags.
- **To stop everything now,** press **Stop all now**. This stops every machine in the pool, even busy ones.

## What goes to a rented machine

- For a sandbox: only the folders it is given, as with any node.
- For a transcription: the recording's sound as the node before it made it, the whisper model, and the node's
  language and hearing settings. Not the recording's name, where it is or who is in it. The machine deletes the sound
  when the work is done and keeps the model for the next one. The lines come back and are saved here.
- Never your catalogue, recordings, people or settings. Fusion refuses a rented machine's requests for those.
- The machine's start-up data holds a key made for that one machine. Anyone who can read instance start-up data in
  your cloud account can read it. Fusion forgets the key and revokes the machine's mesh certificate when the machine
  stops.

## If something goes wrong

| What you see | What to do |
|---|---|
| "doesn't fit the AI budgets" | Raise the budget, lower "Stop after", or pick a cheaper machine type. |
| "didn't join within 15 minutes" | The machine couldn't download Fusion, or couldn't reach this computer. Check the build address and its SHA-256, and that the mesh is on. |
| "no Fusion build for the machines to download" | Set the pool's build address and SHA-256. |
| A machine shows "starting" for a long time | It stops by itself after the start time. The pool's log under the list says what happened. |
| "the cost layer isn't running, so nothing can ask you" | Costs aren't set up in this Fusion. Set the pool to **Allowed without asking**, or start Fusion normally. |
| "you declined starting a machine" | You rejected the request. The next waiting run asks again. |
| "set the machines' price an hour" | Set **Rented machines: price an hour** in Settings › Plugins › AWS. |
| "taken back by its provider 3 times" | Spot capacity is scarce now. Use a pool without spot for this work. |
| "has a GPU … but its Fusion can't use it" | Set the pool's build address to one made with `make linux-gpu`. |
| "Let the instance end itself" is asked for | Turn it on in Settings › Plugins › Lambda. Without it, a forgotten machine could keep costing money. |
