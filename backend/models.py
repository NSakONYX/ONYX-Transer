from pydantic import BaseModel, Field


class SendRequest(BaseModel):
    address: str = Field(min_length=3, max_length=100)

    files: list[str] = Field(min_length=1, max_length=256)


class SettingsUpdate(BaseModel):
    device_name: str = Field(min_length=1, max_length=64, pattern=r"^[a-zA-Z0-9._-]+$")

    receive_directory: str = Field(min_length=1, max_length=4096)

    max_outgoing_sessions: int = Field(ge=1, le=16)
