-- Emails and names compare byte by byte, so look-alike letters never count as the same account.
CREATE TABLE users (
	id BINARY(16) PRIMARY KEY,
	email VARCHAR(254) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL UNIQUE,
	password_hash VARCHAR(255) NOT NULL,
	created_at DATETIME(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3)
);

-- An account is only created once its code is entered. The password waits here, so whoever asked for a code can't
-- choose the password of someone else who asked for one too.
CREATE TABLE email_codes (
	id BINARY(16) PRIMARY KEY,
	purpose ENUM('register', 'reset') NOT NULL,
	email VARCHAR(254) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL,
	code_hash VARCHAR(255) NOT NULL,
	password_hash VARCHAR(255) NULL,
	attempts TINYINT UNSIGNED NOT NULL DEFAULT 0,
	expires_at DATETIME(3) NOT NULL,
	KEY (email),
	KEY (expires_at)
);

-- A row is a signed-in computer. Deleting it signs the computer out.
CREATE TABLE devices (
	id BINARY(16) PRIMARY KEY,
	user_id BINARY(16) NOT NULL,
	public_key BINARY(32) NOT NULL UNIQUE,
	token_hash BINARY(32) NOT NULL UNIQUE,
	name VARCHAR(64) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL,
	operating_system VARCHAR(16) NOT NULL,
	address VARCHAR(45) NULL,
	created_at DATETIME(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3),
	last_seen_at DATETIME(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3),
	FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE
);

CREATE TABLE attempts (
	id BIGINT UNSIGNED PRIMARY KEY AUTO_INCREMENT,
	kind ENUM('send', 'login') NOT NULL,
	email VARCHAR(254) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL,
	ip VARCHAR(45) NOT NULL,
	created_at DATETIME(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3),
	KEY (kind, email, created_at),
	KEY (kind, ip, created_at),
	KEY (created_at)
);
