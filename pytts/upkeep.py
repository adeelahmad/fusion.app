"""Upkeep a page asks for but shouldn't wait on: collections brought up to date, notes and metadata indexed for
search, the activity log. It runs on the store's second connection (Store.side), waited for only briefly: when
another process (a run, the watcher) holds the catalogue's write lock, the wait happens there, and the connection
that answers the pages carries on with what's already there."""

import asyncio
from typing import Any, Awaitable, Callable, Dict, List, Set

Work = Callable[[Any], Awaitable[Any]]
_running: Dict[int, Dict[str, "asyncio.Future[Any]"]] = {}
_loose: Dict[int, List["asyncio.Future[Any]"]] = {}
_stuck: Dict[int, Set["asyncio.Future[Any]"]] = {}  # upkeep that outlasted its wait: the side connection is busy


def _quiet(t: "asyncio.Future[Any]") -> None:
    if not t.cancelled():
        t.exception()  # retrieved: upkeep that failed (locked for long, the store closed) is tried again next time


async def _on_side(store: Any, work: Work) -> Any:
    side = await store.side()
    try:
        return await work(side)
    except BaseException:
        try:
            await side.db.rollback()  # a failed write mustn't leave a transaction open there
        except Exception:
            pass
        raise


async def _wait(store: Any, t: "asyncio.Future[Any]", wait: float) -> bool:
    stuck = _stuck.setdefault(id(store), set())
    if any(not x.done() for x in stuck):
        wait = 0  # upkeep is still waiting for the write lock (this queues behind it, or is it): don't wait again
    if wait <= 0:
        return t.done() and not t.cancelled() and t.exception() is None
    try:
        await asyncio.wait_for(asyncio.shield(t), wait)
        return True
    except asyncio.TimeoutError:  # it carries on; until it's done, other upkeep isn't waited for
        stuck.add(t)
        t.add_done_callback(stuck.discard)
        return False
    except Exception:  # it failed (tried again next time)
        return False


async def soon(store: Any, name: str, work: Work, wait: float) -> bool:
    """work(side store), one at a time per name and store; wait up to `wait` seconds. True when it finished."""
    tasks = _running.setdefault(id(store), {})
    t = tasks.get(name)
    if t is None or t.done():
        t = asyncio.ensure_future(_on_side(store, work))
        t.add_done_callback(_quiet)
        tasks[name] = t
    return await _wait(store, t, wait)


async def side_task(store: Any, work: Work, wait: float) -> bool:
    """work(side store) on its own (each call runs); wait up to `wait` seconds."""
    t = asyncio.ensure_future(_on_side(store, work))
    t.add_done_callback(_quiet)
    pending = _loose.setdefault(id(store), [])
    pending[:] = [x for x in pending if not x.done()] + [t]
    return await _wait(store, t, wait)


async def settle(store: Any, timeout: float = 5) -> None:
    """Before the store closes: let its upkeep finish (a little while), then stop what's left."""
    _stuck.pop(id(store), None)
    left = [t for t in list(_running.pop(id(store), {}).values()) + _loose.pop(id(store), []) if not t.done()]
    if not left:
        return
    try:
        await asyncio.wait_for(asyncio.gather(*left, return_exceptions=True), timeout)
    except (asyncio.TimeoutError, Exception):
        for t in left:
            t.cancel()
