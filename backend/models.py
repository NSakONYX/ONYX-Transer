from pydantic import BaseModel, Field


class SendRequest(BaseModel):
    address: str = Field(min_length=3, max_length=100)

    files: list[str] = Field(min_length=1, max_length=256)
