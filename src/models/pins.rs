//! Exact Hugging Face revision, byte size and SHA-256 pins for first-party approved models.
//! Pinned so a later repo commit or tampered mirror cannot silently swap weights.

#[derive(Clone, Copy, Debug)]
pub struct Pin {
    pub repo: &'static str,
    pub revision: &'static str,
    pub remote: &'static str,
    pub expected_size: u64,
    pub sha256: &'static str,
}

pub static PINS: &[Pin] = &[
    Pin { repo: "Qwen/Qwen2.5-0.5B-Instruct-GGUF", revision: "9217f5db79a29953eb74d5343926648285ec7e67", remote: "qwen2.5-0.5b-instruct-q4_k_m.gguf", expected_size: 491400032, sha256: "74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db" },
    Pin { repo: "Qwen/Qwen2.5-0.5B-Instruct", revision: "7ae557604adf67be50417f59c2c2f167def9a775", remote: "tokenizer.json", expected_size: 7031645, sha256: "c0382117ea329cdf097041132f6d735924b697924d6f6fc3945713e96ce87539" },
    Pin { repo: "Qwen/Qwen2.5-1.5B-Instruct-GGUF", revision: "91cad51170dc346986eccefdc2dd33a9da36ead9", remote: "qwen2.5-1.5b-instruct-q4_k_m.gguf", expected_size: 1117320736, sha256: "6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e" },
    Pin { repo: "Qwen/Qwen2.5-1.5B-Instruct", revision: "989aa7980e4cf806f80c7fef2b1adb7bc71aa306", remote: "tokenizer.json", expected_size: 7031645, sha256: "c0382117ea329cdf097041132f6d735924b697924d6f6fc3945713e96ce87539" },
    Pin { repo: "openai/whisper-tiny.en", revision: "87c7102498dcde7456f24cfd30239ca606ed9063", remote: "config.json", expected_size: 1937, sha256: "b5366317df280f79e6cc366f259f379674f81a8721d458acf2e00680ccb10b1d" },
    Pin { repo: "openai/whisper-tiny.en", revision: "87c7102498dcde7456f24cfd30239ca606ed9063", remote: "model.safetensors", expected_size: 151060136, sha256: "db59695928ded6043adaef491a53ef4e12da9611184d77c53baa691a60b958ad" },
    Pin { repo: "openai/whisper-tiny.en", revision: "87c7102498dcde7456f24cfd30239ca606ed9063", remote: "tokenizer.json", expected_size: 2405679, sha256: "5eb60cec1e77aeeb6869a2bb5a8e01a84c3fe5d072d75369343021fe6f5310d0" },
    Pin { repo: "openai/whisper-base.en", revision: "911407f4214e0e1d82085af863093ec0b66f9cd6", remote: "config.json", expected_size: 1937, sha256: "160c1df40a60d4ef5a6014d536fd845c33aabfd1f318458ac7f87cfe91ebbe76" },
    Pin { repo: "openai/whisper-base.en", revision: "911407f4214e0e1d82085af863093ec0b66f9cd6", remote: "model.safetensors", expected_size: 290401888, sha256: "d4dd5542fd6a1d35639e21384238f3bfe6c557c849d392b5905d33ee29e71db5" },
    Pin { repo: "openai/whisper-base.en", revision: "911407f4214e0e1d82085af863093ec0b66f9cd6", remote: "tokenizer.json", expected_size: 2405679, sha256: "5eb60cec1e77aeeb6869a2bb5a8e01a84c3fe5d072d75369343021fe6f5310d0" },
    Pin { repo: "openai/whisper-small", revision: "973afd24965f72e36ca33b3055d56a652f456b4d", remote: "config.json", expected_size: 1967, sha256: "e6a2b489da1b5aed65a8eb8d1e7466fa867ad5643a8bc138ba708bd56b2875c4" },
    Pin { repo: "openai/whisper-small", revision: "973afd24965f72e36ca33b3055d56a652f456b4d", remote: "model.safetensors", expected_size: 966995080, sha256: "1d7734884874f1a1513ed9aa760a4f8e97aaa02fd6d93a3a85d27b2ae9ca596b" },
    Pin { repo: "openai/whisper-small", revision: "973afd24965f72e36ca33b3055d56a652f456b4d", remote: "tokenizer.json", expected_size: 2480466, sha256: "27fc476bfe7f17299480be2273fc0608e4d5a99aba2ab5dec5374b4482d1a566" },
    // Compact Q8_0 GGUF conversions (Candle `model.*` tensor layout) of OpenAI multilingual whisper-small
    // and English-only whisper-tiny.en. Saved locally as `model.gguf` in their preset folders.
    Pin { repo: "oxide-lab/whisper-small-GGUF", revision: "67b1bf8be07d7a0b836fbf1ecd354b19383ac288", remote: "whisper-small-q8_0.gguf", expected_size: 258781600, sha256: "26d317490c2eb1b06ab36c28a13a0cf6fedb04e019d43fbe80bdec37b71cebf4" },
    Pin { repo: "lmz/candle-whisper", revision: "02d8350e5402f18725eadb6101b4963d181b0b5e", remote: "model-tiny-en-q80.gguf", expected_size: 41841216, sha256: "07997efe0b8d3577fc45d9b307ef578a01346f4088a5da4bd92377aaa3f72986" },
    Pin { repo: "hexgrad/Kokoro-82M", revision: "f3ff3571791e39611d31c381e3a41a3af07b4987", remote: "config.json", expected_size: 2351, sha256: "5abb01e2403b072bf03d04fde160443e209d7a0dad49a423be15196b9b43c17f" },
    Pin { repo: "hexgrad/Kokoro-82M", revision: "f3ff3571791e39611d31c381e3a41a3af07b4987", remote: "kokoro-v1_0.pth", expected_size: 327212226, sha256: "496dba118d1a58f5f3db2efc88dbdc216e0483fc89fe6e47ee1f2c53f18ad1e4" },
    Pin { repo: "hexgrad/Kokoro-82M", revision: "f3ff3571791e39611d31c381e3a41a3af07b4987", remote: "voices/af_heart.pt", expected_size: 523425, sha256: "0ab5709b8ffab19bfd849cd11d98f75b60af7733253ad0d67b12382a102cb4ff" },
    Pin { repo: "hexgrad/Kokoro-82M", revision: "f3ff3571791e39611d31c381e3a41a3af07b4987", remote: "voices/af_bella.pt", expected_size: 523425, sha256: "8cb64e02fcc8de0327a8e13817e49c76c945ecf0052ceac97d3081480e8e48d6" },
    Pin { repo: "hexgrad/Kokoro-82M", revision: "f3ff3571791e39611d31c381e3a41a3af07b4987", remote: "voices/af_sky.pt", expected_size: 523351, sha256: "c799548aed06e0cb0d655a85a01b48e7f10484d71663f9a3045a5b9362e8512c" },
    Pin { repo: "hexgrad/Kokoro-82M", revision: "f3ff3571791e39611d31c381e3a41a3af07b4987", remote: "voices/am_michael.pt", expected_size: 523435, sha256: "9a443b79a4b22489a5b0ab7c651a0bcd1a30bef675c28333f06971abbd47bd37" },
    Pin { repo: "hexgrad/Kokoro-82M", revision: "f3ff3571791e39611d31c381e3a41a3af07b4987", remote: "voices/am_onyx.pt", expected_size: 523420, sha256: "e8452be16cd0f6da7b4579eaf7b1e4506e92524882053d86d72b96b9a7fed584" },
    Pin { repo: "hexgrad/Kokoro-82M", revision: "f3ff3571791e39611d31c381e3a41a3af07b4987", remote: "voices/am_eric.pt", expected_size: 523420, sha256: "ada66f0eefff34ec921b1d7474d7ac8bec00cd863c170f1c534916e9b8212aae" },
    Pin { repo: "hexgrad/Kokoro-82M", revision: "f3ff3571791e39611d31c381e3a41a3af07b4987", remote: "voices/bf_emma.pt", expected_size: 523420, sha256: "d0a423deabf4a52b4f49318c51742c54e21bb89bbbe9a12141e7758ddb5da701" },
    Pin { repo: "hexgrad/Kokoro-82M", revision: "f3ff3571791e39611d31c381e3a41a3af07b4987", remote: "voices/bf_isabella.pt", expected_size: 523440, sha256: "cdd4c37003805104d1d08fb1e05855c8fb2c68de24ca6e71f264a30aaa59eefd" },
    Pin { repo: "hexgrad/Kokoro-82M", revision: "f3ff3571791e39611d31c381e3a41a3af07b4987", remote: "voices/bm_george.pt", expected_size: 523430, sha256: "f1bc812213dc59774769e5c80004b13eeb79bd78130b11b2d7f934542dab811b" },
    Pin { repo: "hexgrad/Kokoro-82M", revision: "f3ff3571791e39611d31c381e3a41a3af07b4987", remote: "voices/bm_lewis.pt", expected_size: 523425, sha256: "b5204750dcba01029d2ac9cec17aec3b20a6d64073c579d694a23cb40effbd0e" },
    Pin { repo: "santiagomed/candle-moondream", revision: "79c9146a2371130ebf1d890ab7ed06d7dfff55be", remote: "model-q4_0.gguf", expected_size: 1513740160, sha256: "cdde43dcf5f4249111ad36cadd8810ea88bf3aabb33de2bab0146e50a31d78c0" },
    Pin { repo: "santiagomed/candle-moondream", revision: "79c9146a2371130ebf1d890ab7ed06d7dfff55be", remote: "tokenizer.json", expected_size: 2114924, sha256: "337da36be7a71a6e88aa9148967a7bc8736f4b47c7de8e19ba92b89e80734cfc" },
];

pub fn find(repo: &str, remote: &str) -> Option<&'static Pin> {
    PINS.iter().find(|p| p.repo == repo && p.remote == remote)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sha256_is_hex() {
        for p in PINS {
            assert_eq!(p.sha256.len(), 64);
            assert!(p.sha256.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
            assert_eq!(p.revision.len(), 40);
        }
    }
}
