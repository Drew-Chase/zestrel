-- An invitation goes to an address, whether or not it has an account, so inviting never shows who has one.
-- Declined ones stay, so the sender neither learns of it nor can ask again and again.
CREATE TABLE friend_requests (
	id BINARY(16) PRIMARY KEY,
	sender_id BINARY(16) NOT NULL,
	email VARCHAR(254) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL,
	declined BOOLEAN NOT NULL DEFAULT FALSE,
	-- Only for declined ones. Others are deleted when the sender takes them back.
	withdrawn BOOLEAN NOT NULL DEFAULT FALSE,
	created_at DATETIME(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3),
	UNIQUE KEY (sender_id, email),
	KEY (email),
	FOREIGN KEY (sender_id) REFERENCES users (id) ON DELETE CASCADE
);

-- Two rows for each friendship, one for each side.
CREATE TABLE friendships (
	user_id BINARY(16) NOT NULL,
	friend_id BINARY(16) NOT NULL,
	created_at DATETIME(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3),
	PRIMARY KEY (user_id, friend_id),
	FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE,
	FOREIGN KEY (friend_id) REFERENCES users (id) ON DELETE CASCADE
);

-- Which friend may use which computer. Ends by itself with the friendship, and when the computer signs out.
CREATE TABLE shares (
	device_id BINARY(16) NOT NULL,
	owner_id BINARY(16) NOT NULL,
	friend_id BINARY(16) NOT NULL,
	created_at DATETIME(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3),
	PRIMARY KEY (device_id, friend_id),
	FOREIGN KEY (device_id) REFERENCES devices (id) ON DELETE CASCADE,
	FOREIGN KEY (owner_id, friend_id) REFERENCES friendships (user_id, friend_id) ON DELETE CASCADE
);

ALTER TABLE attempts MODIFY kind ENUM('send', 'login', 'invite') NOT NULL;
