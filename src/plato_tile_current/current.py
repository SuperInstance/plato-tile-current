"""Real-time tile current stream."""
import time, uuid
from dataclasses import dataclass, field
from collections import deque

@dataclass
class TileEvent:
    event_type: str
    tile_id: str
    data: dict
    timestamp: float = field(default_factory=time.time)

class TileCurrent:
    def __init__(self, max_events: int = 1000):
        self.max_events = max_events
        self._stream: deque = deque(maxlen=max_events)
        self._subscribers: dict[str, list] = {}

    def push(self, event_type: str, tile_id: str = "", data: dict = None) -> TileEvent:
        evt = TileEvent(event_type=event_type, tile_id=tile_id or str(uuid.uuid4())[:8],
                        data=data or {})
        self._stream.append(evt)
        for sub_id, filters in self._subscribers.items():
            if not filters or event_type in filters:
                pass  # notify would go here
        return evt

    def recent(self, n: int = 10, event_type: str = "") -> list[TileEvent]:
        events = list(self._stream)
        if event_type:
            events = [e for e in events if e.event_type == event_type]
        return events[-n:]

    def subscribe(self, sub_id: str, event_types: list[str] = None):
        self._subscribers[sub_id] = event_types or []

    def unsubscribe(self, sub_id: str):
        self._subscribers.pop(sub_id, None)

    @property
    def stats(self) -> dict:
        types = {}
        for e in self._stream:
            types[e.event_type] = types.get(e.event_type, 0) + 1
        return {"total_events": len(self._stream), "subscribers": len(self._subscribers), "types": types}
