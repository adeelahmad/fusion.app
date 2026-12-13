"""Stand-in for the device check pytts reports in doctor/preflight."""
MPS_MIN_TORCH = "2.6"


def default_device():
    import torch
    return torch.device("cuda" if torch.cuda.is_available() else "cpu")
