from typing import Annotated, Literal

from pydantic import (
    BaseModel,
    Field,
    StringConstraints,
    field_validator,
    model_validator,
)

from .config import MAX_BANDWIDTH

Fingerprint = Annotated[str, StringConstraints(pattern=r"^[a-f0-9]{64}$")]
Priority = Literal["high", "normal", "low"]
MAX_RECIPIENTS = 32


def readable(name):
    """Return a name for the user interface without outer spaces."""
    name = name.strip()
    if not name or any(ord(char) < 32 or 127 <= ord(char) <= 159 for char in name):
        raise ValueError("Enter a name without control characters")
    return name


class PairRequest(BaseModel):
    name: str = Field(min_length=1, max_length=64)

    expected_fingerprint: str = Field(pattern=r"^[a-fA-F0-9]{64}$")

    certificate_pem: str = Field(min_length=1, max_length=32768)

    ca_pem: str = Field(min_length=1, max_length=32768)

    @field_validator("name")
    @classmethod
    def validate_name(cls, name):
        if not name.strip() or any(
            ord(char) < 32 or 127 <= ord(char) <= 159 for char in name
        ):
            raise ValueError("Invalid device name")
        return name


class ApprovalDecision(BaseModel):
    accept: bool = Field(strict=True)
    # The local folder that a Smart Folder Update compares with.
    base: str | None = Field(default=None, min_length=1, max_length=4096)


class RequestLocation(BaseModel):
    receive_directory: str = Field(min_length=1, max_length=4096)


class PairingStart(BaseModel):
    fingerprint: str = Field(pattern=r"^[a-f0-9]{64}$")
    address: str = Field(min_length=3, max_length=100)


class DirectConnect(BaseModel):
    address: str = Field(min_length=1, max_length=64)
    # The paired device that the user wants to reach.
    expected: Fingerprint | None = None


class ProfileUpdate(BaseModel):
    """Choices for a paired device. Fields that are left out do not change."""

    alias: str | None = Field(default=None, max_length=64)
    favorite: bool = Field(default=False, strict=True)
    receive_directory: str | None = Field(default=None, max_length=4096)
    organize: Literal["none", "day", "month"] = "none"
    auto_accept: bool = Field(default=False, strict=True)
    auto_accept_limit: int = Field(default=1024 ** 3, ge=1, le=2 ** 40, strict=True)
    priority: Priority = "normal"

    @field_validator("alias")
    @classmethod
    def validate_alias(cls, alias):
        return readable(alias) if alias and alias.strip() else None


class GroupUpdate(BaseModel):
    name: str = Field(min_length=1, max_length=64)
    members: list[Fingerprint] = Field(default=[], max_length=256)

    @field_validator("name")
    @classmethod
    def validate_name(cls, name):
        return readable(name)


class QueuePriority(BaseModel):
    priority: Priority


class QueueMove(BaseModel):
    direction: Literal["up", "down", "first"]


class OperationRetry(BaseModel):
    peer_id: Fingerprint


class HistoryExport(BaseModel):
    path: str = Field(min_length=1, max_length=4096)
    format: Literal["csv", "json"]


class SendRequest(BaseModel):
    # An address selects the one device in peer_id. Recipients are found by identity.
    address: str | None = Field(default=None, min_length=3, max_length=100)

    peer_id: Fingerprint | None = None

    recipients: list[Fingerprint] = Field(default=[], max_length=MAX_RECIPIENTS)

    files: list[str] = Field(default=[], max_length=256)

    folders: list[str] = Field(default=[], max_length=16)

    # Without a value, the priority from the profile of each device applies.
    priority: Priority | None = None

    # Send folders as Smart Folder Updates.
    update: bool = Field(default=False, strict=True)

    @model_validator(mode="after")
    def require_selection(self):
        if not self.files and not self.folders:
            raise ValueError("Select a file or a folder")
        if (self.address is None) != (self.peer_id is None):
            raise ValueError("An address needs the identity of its device")
        if bool(self.recipients) == (self.peer_id is not None):
            raise ValueError("Select at least one device")
        self.recipients = list(dict.fromkeys(self.recipients))
        return self


class SettingsUpdate(BaseModel):
    device_name: str = Field(min_length=1, max_length=64, pattern=r"^[a-zA-Z0-9._-]+$")

    receive_directory: str = Field(min_length=1, max_length=4096)

    max_outgoing_sessions: int = Field(ge=1, le=16)

    # Limits in MiB/s for all transfers together. None stands for unlimited.
    send_limit: int | None = Field(default=None, ge=1, le=MAX_BANDWIDTH, strict=True)
    receive_limit: int | None = Field(default=None, ge=1, le=MAX_BANDWIDTH, strict=True)

    automatic_discovery: bool = Field(default=True, strict=True)
    incoming_pairing: bool = Field(default=True, strict=True)
    incoming_transfers: bool = Field(default=True, strict=True)
    notifications: bool = Field(default=True, strict=True)
    minimize_to_tray: bool = Field(default=False, strict=True)
