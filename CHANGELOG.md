# Changelog

All notable changes to this project will be documented in this file.

This project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.0](https://github.com/noirbizarre/kbctl/compare/0.1.0..0.2.0) - 2027-01-02

### 💫 Features

- **cli** Add --color and --no-color to every output - ([614dc31](https://github.com/noirbizarre/kbctl/commit/614dc319685ac762117033018f7da090b9735d2c))
- Discover USB and HID hardware and its keyboards ([#50](https://github.com/noirbizarre/kbctl/issues/50)) - ([c07ea88](https://github.com/noirbizarre/kbctl/commit/c07ea886e4d2859ff94f74c5504770f23491dae2))
- Implement verified host lock control - ([85d851c](https://github.com/noirbizarre/kbctl/commit/85d851c860561c04b9ac0777a5d2bed1cd7ec6bf))
- Add readable keyboard device selectors - ([f829046](https://github.com/noirbizarre/kbctl/commit/f8290461ca74a929c376e0fa71a6e1cd66a18008))
- Classify input devices and list keyboards by default - ([39bebc5](https://github.com/noirbizarre/kbctl/commit/39bebc540e5f61c59f345f8cc6da6af6d18e2494))
- Add concise CLI views and qualified device selectors - ([28e9921](https://github.com/noirbizarre/kbctl/commit/28e9921b628b1714a0aa9a30127ccc16919ba46d))
- Expose device and host-indicator CLI commands - ([b35ef15](https://github.com/noirbizarre/kbctl/commit/b35ef15f3adf88d301055f285935382252ac4508))
- Implement host keyboard indicators - ([5bc5b18](https://github.com/noirbizarre/kbctl/commit/5bc5b18352260128481e4ceed59ce4bbe2552c09))
- Implement Linux input device discovery - ([6061baa](https://github.com/noirbizarre/kbctl/commit/6061baa30da812fe14b3ee7b98001a9dab73d2da))
- Implement backend testing infrastructure - ([fe912ec](https://github.com/noirbizarre/kbctl/commit/fe912ecfef202b6eff74730ed9db693acfdd2247))
- Implement normalized observed keyboard state - ([16f16e4](https://github.com/noirbizarre/kbctl/commit/16f16e471c59159167b02b29aabb53ddde12cdba))
- Implement device registry and identification - ([14e4df4](https://github.com/noirbizarre/kbctl/commit/14e4df45c7fa02f52f8a4b5e0ce7fb1a6ccf846c))
- Define backend contracts and session lifecycle - ([20c75d4](https://github.com/noirbizarre/kbctl/commit/20c75d47a1cef13789d71470c3432749205f867d))
- Define the capability model and refresh cache - ([7249ae9](https://github.com/noirbizarre/kbctl/commit/7249ae934cba474ee42a9fb359e91cee4f7698ec))
- Define the device and keyboard domain model - ([f79225a](https://github.com/noirbizarre/kbctl/commit/f79225a8c2207c07853132034107a89821f931af))

### 📚 Documentation

- **readme** Remove the placeholder logo - ([365e445](https://github.com/noirbizarre/kbctl/commit/365e445fb1bc76e3f2df7edb8d9d3b53860cd376))
- Show everyday keyboard and indicator workflows ([#46](https://github.com/noirbizarre/kbctl/issues/46)) - ([a9e6bf6](https://github.com/noirbizarre/kbctl/commit/a9e6bf639f43cc69b00efcb4c11e40415af855b1))
- Clarify host lock and keyboard LED states - ([fd2c657](https://github.com/noirbizarre/kbctl/commit/fd2c657570e484c1ca9c84e97bd984256fadb4fe))
- Define project architecture and core design decisions - ([bdc366b](https://github.com/noirbizarre/kbctl/commit/bdc366b897b1dc74ce0d29b62ece5e3b96b2f6ae))

### 🧪 Tests

- Pin futures locally instead of boxing them - ([e866ac9](https://github.com/noirbizarre/kbctl/commit/e866ac9de34e9d4c69ece42446261e1aae00887c))

### 🏗️ Build

- **deps** Update Cargo, mise and hook dependencies - ([15a3eb0](https://github.com/noirbizarre/kbctl/commit/15a3eb0c304ec3416eefd0e3d3a16a590d1b9210))
- **deps** Bump the rust-dependencies group across 1 directory with 7 updates ([#48](https://github.com/noirbizarre/kbctl/issues/48)) - ([e17b7e0](https://github.com/noirbizarre/kbctl/commit/e17b7e06ef06a3eda92d5ad30fd4628350406a6c))
- **deps** Bump sha2 from 0.10.9 to 0.11.3 ([#43](https://github.com/noirbizarre/kbctl/issues/43)) - ([56226b4](https://github.com/noirbizarre/kbctl/commit/56226b4b141a665fa6d7d1727ce30f3e51bea7a8))
- **deps** Bump rstest from 0.28.0 to 0.29.1 ([#44](https://github.com/noirbizarre/kbctl/issues/44)) - ([68788c6](https://github.com/noirbizarre/kbctl/commit/68788c6093b5f69eac4949307bef5f342170905c))
- **deps** Update build dependencies - ([71c01c6](https://github.com/noirbizarre/kbctl/commit/71c01c63f6ff2d85429a5119ef0ce261da9bf141))
- **deps** Update rstest requirement from 0.26 to 0.28 - ([61351f4](https://github.com/noirbizarre/kbctl/commit/61351f42c59139c1b0faa625d14f98eb93c4b485))
- **deps** Intialize mise.lock - ([435003f](https://github.com/noirbizarre/kbctl/commit/435003fb6f9b2b0bb51739257ae48b4495aca1db))
- **tpl** Support Linux only and drop Homebrew in the template answers - ([b62d095](https://github.com/noirbizarre/kbctl/commit/b62d095cd2c88235359e288532afaced8d76c7fd))

### Tpl

- Render rust at main - ([6fa8108](https://github.com/noirbizarre/kbctl/commit/6fa8108bc41c553342767da1d9cfdcee50482e36))

## ❤️ New Contributors

* @A3GlS made their first contribution in [#46](https://github.com/noirbizarre/kbctl/pull/46)
## 0.1.0 - 2026-11-20

### Tpl

- Render rust at main - ([0b03c12](https://github.com/noirbizarre/kbctl/commit/0b03c129e6d3666b6c40c1632fc47872d3647c4a))

## ❤️ New Contributors

* @noirbizarre made their first contribution
