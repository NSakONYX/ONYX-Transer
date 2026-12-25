from pydantic import BaseModel, Field, field_validator, model_validator

from .config import MAX_BANDWIDTH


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


class RequestLocation(BaseModel):
    receive_directory: str = Field(min_length=1, max_length=4096)


class PairingStart(BaseModel):
    fingerprint: str = Field(pattern=r"^[a-f0-9]{64}$")
    address: str = Field(min_length=3, max_length=100)


class SendRequest(BaseModel):
    address: str = Field(min_length=3, max_length=100)

    peer_id: str = Field(pattern=r"^[a-f0-9]{64}$")

    files: list[str] = Field(default=[], max_length=256)

    folders: list[str] = Field(default=[], max_length=16)

    @model_validator(mode="after")
    def require_selection(self):
        if not self.files and not self.folders:
            raise ValueError("Select a file or a folder")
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
