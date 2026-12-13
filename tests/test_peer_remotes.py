from pytts.web.server import peer_uri


class Cfg:
    def __init__(self, peer_remotes):
        self.peer_remotes = peer_remotes


PVE = "PFLS4TT-IG3ICWZ-VXHIRXB-KKSB6LM-JDJF22A-45ROCID-EACF6UD"


def test_peer_recording_streams_through_its_remote():
    cfg = Cfg([{"node": PVE, "remote": "pve-files"}])
    assert peer_uri(cfg, "node:PFLS4TT:/zLo/mediaflow/inbox/a b.m4a") == "pve-files:zLo/mediaflow/inbox/a b.m4a"


def test_unknown_node_local_path_and_no_setting():
    assert peer_uri(Cfg([{"node": PVE, "remote": "pve-files"}]), "node:7WKTHRW:/x.m4a") is None
    assert peer_uri(Cfg([{"node": PVE, "remote": "pve-files"}]), "/Users/x/a.m4a") is None
    assert peer_uri(Cfg([]), "node:PFLS4TT:/x.m4a") is None
    assert peer_uri(Cfg(None), "node:PFLS4TT:/x.m4a") is None
