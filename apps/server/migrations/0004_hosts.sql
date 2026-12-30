-- A Windows computer can let its system host the sessions of its own account, also at the login screen. That program has
-- a key and a token of its own, so nothing else on the computer can pretend to be it. Ends when the computer signs out.
CREATE TABLE hosts (
	device_id BINARY(16) PRIMARY KEY,
	public_key BINARY(32) NOT NULL UNIQUE,
	token_hash BINARY(32) NOT NULL UNIQUE,
	created_at DATETIME(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3),
	FOREIGN KEY (device_id) REFERENCES devices (id) ON DELETE CASCADE
);
