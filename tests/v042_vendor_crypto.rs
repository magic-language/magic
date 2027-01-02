#![forbid(unsafe_code)]

pub mod common;

use common::{ALL, Engine, HOSTS, Project, exact, parity, run};

const SHA: &[(usize, &str, &str)] = &[
    (0, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e"),
    (1, "084fed08b978af4d7d196a7446a86b58009e636b611db16211b65a9aadff29c5", "e45bf5817ddf94aa2f7a407071f0eedc6beb98f768b4cd33d1176d44d1563a45a5d7212290eb7670c6786b13591aedac86478993895e8b24e612014abaa6ba04"),
    (3, "6ab0dba1f4f1dfbb37b4f9eeb092c09fca4900ad32bdcd147d8dde35d6c87c35", "8853167ab14c043919981a6409307ef68b5b726f4b80dcab259daa24b7cabcb8b4bbfd3e2e36ed98465059661f672e6529cdcc673e7eabfa78dd3186745b112a"),
    (55, "e7313d333c272e639f790978283f9eb392e843d0f29b7016828bb1daa4aac70b", "14fd424b1fcadee624da946ab03f7e1def7c0d6e00f689594319881a26ff30b875ba4c622ac13100c8cc784c9c2eb23159aecbb4a02e3999062f551193e2b256"),
    (56, "4324d65f3c103567f5589c710bc08f8523f929a9272e3af36fc968e52abc6c27", "480fa85be41ef55a41208ca28ffc8743c91cf7d24758defe6f95bfb16de614fc86b701034896b047dd571de4318853d80e0809df162f1752cb26da6ddb94a0dd"),
    (57, "35df609437dcfea3279283ab79fd554e2bf78f8f7ae2de532d8ee300b09e8f73", "0582c85feba6881e7c3c371a82a645547a1a9bdb3fd0709d6a42e271697333b23d1692ff0076071fef520f46d04ca74c2b088b58a60ade3ba0c18380d230789c"),
    (63, "81c80242132f230c3bd41b3e63bbcff16107339549214a99614ff26664625055", "ecd42a703a4e93e163d60d55e3785b1a763838b0351bc2e6f7c94b4bfb24f9aa15da5d744ebcebe11f0fc4315d45ba3a047b6e60e07448357f2795bf34b73502"),
    (64, "39e3d7b6b5d075d37d053ad89b24b41bef4f3c29760c84447cab3f3be1882241", "8f3cc30b3fb5bf963688a46488249248ac2c67f0f85a145233c6c1e3c16dcd1df634c07d1d31da02576f65b9cf64e1c3fdb318b689b8a14e2e9552bcf30fb133"),
    (65, "aacca6ff74fdbb296d165a45cecfa04e5127bc008770fbbdd48006f2d2fae95e", "22050d1b2c5bd016c4b04c3e84f513ffbbbc057f83dc9ab196fee6684e5ee19d98b84c6538b3c5e1fc67dbc484e9d0a198254e41d0fa0cf5106991e106632419"),
    (111, "67d9492e628fd376e0b2efec8ca2b99b123e202cf620deb270728df979b2f73e", "68cffa6d0d76f309c9ce0d35280939f8e25990c43b7b086ccdf709be35b07d4ddba599541ff2b1c19d34ea49aeafb9659adb7ac3c0b078bb30a22d57fc6687ef"),
    (112, "96b928cff8528dbb99602c709a65b846cb6467acb8b722f0d758e4dc27bfc508", "d0865c524d1dddf7c23b799c413f5adcd7caefd3f66a9b49750ec81066012c25a8bcf94ddea6dc525691673097ca40e0101e897fc97218cfdb0704084e2bef4b"),
    (113, "cded73eed7df41eecd1ead825a38ca8763a9e910d5181c8ad8f201cc8ff2cbe4", "606314353bd419f9f7720e8297f2af8a9ed5f0bb0bed29b716bf18e34577623ae7effa46f496bd4282134e7e895284a4760a910d2ad8ec11e9dd75863058cd9c"),
    (119, "9ce7368e4daf32341631b492e80359dc9f594b48453cd0dd5bf0b19279cc177e", "236bdd7f38a611b5014b239245c381ae5d20a96f1e5b3178227c00056b7fa8c44ef54880085d82b7e20cd65f2bfda1326696c3f94a6a5bad0cb5ce289aa46167"),
    (120, "7836b787757e95e58b3ca5aec90b1b004e8deba1e50e9675af9cabf1a13a04b5", "4bd16fefaa35cc2df9fbb8ff379ec04a4070ffd5d4992574af239fa175534df87cbedceeb96be08e15090a78b83a328a2900c5411683ab47bab914591048548f"),
    (127, "a8d23e75d936f303d248888d9b165ee543f4cbafcad3c9dd2a79bd84faa11d07", "e0b6a20f1c0c88970a9340152cd5a1c1ecf3d3b8de55102741879438079473540133b812706e5dbec322c8c9523b6fc8c6d16ee626e87ad5fe3d2916afedc369"),
    (128, "d2742f1f4ac6bb7ca2b239ee18402ba8b3f9f8e652d2a72973c2b9ba11c08cf6", "99b16f17aa0b969a5b8f08f367719d516e330ccd2660b6f0688ec031dbc783de50a1cd185a2568dba75070a2403d17d4741d163578515dfd2ff756ddfe4d47b1"),
    (129, "307f8fc2c1622b92762e818d39a185d4d667ad49a4b07ceae1f4afa008a93ec4", "a1556e29185778aa5991e34b8884c840d589f0fbb4b8ed590e51e9ac4eb03a008125000db2671f8fe7f485b59a77b518670078ecb41a54b4cd02a7f1d2ca4c6d"),
    (191, "52be17f8f5d0b166f3b1917d2b6bb862083001967fd0aa39d2da9947eeba437d", "e5ccdc9c1fb1da19e8db56c371e837ebb5015cbe3bfb4275d477335c36f493c859b84b1cbff0f6da077f6a4535a9c154576191100769aadeaa2b4bd7b370946e"),
    (192, "ec6732214091fa8455ee2251fb756475b04ec62610fbceaa64218a11faf571cd", "800d33c5feea8029d4a8b09f029110e10b56261510870f866fe78110473ad142239e00c9f30436571aa5f7a4a712f95f5d05a137191df48c0a20ad5a84c75c85"),
    (255, "3c8af6e36699077166f180b277f93992e354c66a63a3541ef18d61524eac85e9", "c2e3bb67012f9eb526202efa59997933f7d3e75e7ded738818bc27d94977f4573afddb1b2793745701e62affa3b7a1c8262c992a321f488a6b1942a4795bab98"),
    (256, "d9c76fa34978cb9620dab8c3f46bbe075fddc145eb282b39009141f98d0cfe82", "e49c208e41556e859d1a52d14784a061c2d5ae2c8690a5360e9f9344f60861c1362a9ec05a9f08a4167b3da41bdd122a387413dd06976470e4beff5053f2ac71"),
    (257, "b65c390e4482123ae81c3462cd2ce5bac55cd9dfde2fcf9295c7d320ee453fc5", "a8f13f5f1f09e5c21370bd3e0f3a60ce9987663b95068a2cc9a2bc5cbfdc4c34611325699468e00350bd2e06a62c6cad8710001d407971f5e4e3d1dc6b484fdd"),
    (1000, "1e9bc38cbf860b9ec31918b065f9b52476c549a782e0e7990bed8ce3868d2371", "00e36fccf193e59697a92b5ab24666ce6326d7fa16bf10832d0991ddc591112e9dfa6a636950ed9c4d67344a760654c2ff7785e1d60094d651038735b5dccabd"),
    (4096, "7486da8f1e13943fae21a0b043f1e99640d7d8ebafb25266478b5cddae1272b5", "ed3ea71e2627334fc7fe8443d74b5851007086fefe73543a4423718cd9e0eb24e5fc80675e02cef94055944f65e1df45a8f69f776f59a4c3e32031ca7ef07387"),
];

const HMAC_RFC4231: &[(&str, &str, &str)] = &[
    ("0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b", "4869205468657265", "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"),
    ("4a656665", "7768617420646f2079612077616e7420666f72206e6f7468696e673f", "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"),
    ("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd", "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe"),
    ("0102030405060708090a0b0c0d0e0f10111213141516171819", "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd", "82558a389a443c0ea4cc819899f2083a85f0faa3e578f8077a2e3ff46729665b"),
    ("0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c", "546573742057697468205472756e636174696f6e", "a3b6167473100ee06e0c796c2955552bfa6f7c0a6a8aef8b93f860aab0cd20c5"),
    ("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "54657374205573696e67204c6172676572205468616e20426c6f636b2d53697a65204b6579202d2048617368204b6579204669727374", "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"),
    ("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "5468697320697320612074657374207573696e672061206c6172676572207468616e20626c6f636b2d73697a65206b657920616e642061206c6172676572207468616e20626c6f636b2d73697a6520646174612e20546865206b6579206e6565647320746f20626520686173686564206265666f7265206265696e6720757365642062792074686520484d414320616c676f726974686d2e", "9b09ffa71b942fcb27635fbcd5b0e944bfdc63644f0713938a7f51535c3a35e2"),
];

const HMAC_KEY_LENGTHS: &[(usize, usize, &str)] = &[
    (0, 0, "b613679a0814d9ec772f95d778c35fc5ff1697c493715653c6c712144292c5ad"),
    (0, 5, "641133b0f04c5235650c2c8cf758d282fe6d58748b8f9611cb63ae5d2b61f593"),
    (1, 1, "29482d48f4c7d300c53bd826466ed037f992e20e12c1a378fb843bef991c4186"),
    (20, 50, "8a7d0e0ddb07cd3d80f30cee3e4e2258bbe0a6382d6d9bd1ead3b6b9fa45e6b8"),
    (63, 64, "874a95872a95a0c213e91a11ae5f128d8b399e82b71481d4fa21f86f01d56407"),
    (64, 64, "5bc06492d41dfdf3ad044ed4121556b97ae51ec46d854c9b92bc4ed5e28cd68a"),
    (65, 64, "d8ecd2b0514fb0ab8418ee7634a93aca3cda3d0e2dd6637c4824078451705169"),
    (127, 55, "df9717f2f0734d83c3b8f9678ade740a4ed197a067e7e036ef310624befd2ab9"),
    (128, 56, "a222a8f405c88767880d43748b0dd584ce08454f870c5d756676d9845e708bcc"),
    (200, 300, "d70ba7462370c99ae2c4451594f7451299fce31693e57d86d35820b8a44b40d3"),
];

const ED25519: &[(&str, &str, &str, &str)] = &[
    ("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60", "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "", "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"),
    ("4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb", "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c", "72", "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"),
    ("c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7", "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025", "af82", "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a"),
    ("833fe62409237b9d62ec77587520911e9a759cec1d19755b7da901b96dca3d42", "ec172b93ad5e563bf4932c70e1245034c35467ef2efd4d64ebf819683467e2bf", "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f", "dc2a4459e7369633a52b1bf277839a00201009a3efbf3ecb69bea2186c26b58909351fc9ac90b3ecfdfbc7c66431e0303dca179c138ac17ad9bef1177331a704"),
];

const ED25519_EDGES: &[(&str, &str, &str, &str, bool)] = &[
    ("wycheproof_valid", "7d4d0e7f6153a69b6242b522abbee685fda4420f8834b108c3bdae369ef549fa", "54657374", "7c38e026f29e14aabd059a0f2db8b0cd783040609a8be684db12f82a27774ab07a9155711ecfaf7f99f277bad0c6ae7e39d4eef676573336a5c51eb6f946b30d", true),
    ("wycheproof_malleated", "7d4d0e7f6153a69b6242b522abbee685fda4420f8834b108c3bdae369ef549fa", "54657374", "7c38e026f29e14aabd059a0f2db8b0cd783040609a8be684db12f82a27774ab067654bce3832c2d76f8f6f5dafc08d9339d4eef676573336a5c51eb6f946b31d", false),
    ("small_order_key_0", "0100000000000000000000000000000000000000000000000000000000000000", "6d30", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572d20a1feb8ca954ab000000000000000000000000000000000000000000000000", false),
    ("small_order_key_1", "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac037a", "6d32", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572d20a1feb8ca954ab000000000000000000000000000000000000000000000000", false),
    ("small_order_key_2", "0000000000000000000000000000000000000000000000000000000000000080", "6d30", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572d20a1feb8ca954ab000000000000000000000000000000000000000000000000", false),
    ("small_order_key_3", "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc05", "6d30", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572d20a1feb8ca954ab000000000000000000000000000000000000000000000000", false),
    ("small_order_key_4", "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f", "6d30", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572d20a1feb8ca954ab000000000000000000000000000000000000000000000000", false),
    ("small_order_key_5", "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc85", "6d30", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572d20a1feb8ca954ab000000000000000000000000000000000000000000000000", false),
    ("small_order_key_6", "0000000000000000000000000000000000000000000000000000000000000000", "6d31", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572d20a1feb8ca954ab000000000000000000000000000000000000000000000000", false),
    ("small_order_key_7", "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac03fa", "6d39", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572d20a1feb8ca954ab000000000000000000000000000000000000000000000000", false),
    ("mixed_order_key", "9158312a9a8d6e3b34c891d6d61444f8b8211c5117ebad15bdb0bd68b07e0245", "6d3236", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca57286c6f053c4e0c8b9b8c8338864c1332b0dd60fa7eae455987074e173093ff604", true),
    ("mixed_order_key_cofactored", "9158312a9a8d6e3b34c891d6d61444f8b8211c5117ebad15bdb0bd68b07e0245", "6d30", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572e290616c22166a1f873a91abb88d7cd02995904039a63b821edb0d667f485508", true),
    ("mixed_order_r_cofactored", "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "6d30", "6a84d583f06569edb3f5ed77df65544b27d6948b4f0b2cb76f33dd8413b207197361467ad8ceecab112a5c63896f96753bf549194c446cba33fcf2ee673a000b", true),
    ("mixed_order_both", "9158312a9a8d6e3b34c891d6d61444f8b8211c5117ebad15bdb0bd68b07e0245", "6d32", "6a84d583f06569edb3f5ed77df65544b27d6948b4f0b2cb76f33dd8413b207195160ce4ddaaec09eb01d73598c5c0956c769e6a97ec96080fcd2f261ba764c03", true),
    ("mixed_order_both_cofactored", "9158312a9a8d6e3b34c891d6d61444f8b8211c5117ebad15bdb0bd68b07e0245", "6d30", "6a84d583f06569edb3f5ed77df65544b27d6948b4f0b2cb76f33dd8413b20719d9e33b2f482cfbc3a55d2ab1c78c9d8d06fc782f0f0a4386993033bbf4d6590c", true),
    ("small_order_r_with_valid_key", "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "736d616c6c2072", "010000000000000000000000000000000000000000000000000000000000000010682287809174984e19aa6c2884827cceba4bc7edba317a760b9ed8f998920f", true),
    ("noncanonical_r", "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "6e632072", "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f35b735f756bcb8a4e6662177d71854a210ea7bdbcd8fa442f16a871671059605", false),
    ("negative_zero_r", "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "6e7a2072", "01000000000000000000000000000000000000000000000000000000000000801841524d2491b69084dec3fdd9584a20d363b2ff7c7fbbe8b66cbbb7c9739f00", false),
    ("noncanonical_key", "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f", "6e632061", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572d20a1feb8ca954ab000000000000000000000000000000000000000000000000", false),
    ("negative_zero_key", "0100000000000000000000000000000000000000000000000000000000000080", "6e7a2061", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572d20a1feb8ca954ab000000000000000000000000000000000000000000000000", false),
    ("honest", "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "686f6e657374", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572fcb4548696eed99aeae892eb5c918985e0582b13f8b91f18632bdd7b6d51d506", true),
    ("s_plus_1l", "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "686f6e657374", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572e9884ae3b051ecf2c0858a8e3b8b689ae0582b13f8b91f18632bdd7b6d51d516", false),
    ("s_plus_2l", "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "686f6e657374", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca572d65c4040cbb4fe4a972282311a8547afe0582b13f8b91f18632bdd7b6d51d526", false),
    ("s_plus_7l", "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "686f6e657374", "7767a3242dc9b58bbc68488c1265cc6cc5f26c6f3c88a5d55e901b0734dca57277800d114fa45a03c73258607366a217e1582b13f8b91f18632bdd7b6d51d576", false),
    ("s_equals_l", "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "", "0100000000000000000000000000000000000000000000000000000000000000edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010", false),
    ("s_all_ones", "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "", "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff", false),
    ("zero_signature", "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "", "00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000", false),
    ("key_off_curve", "0200000000000000000000000000000000000000000000000000000000000000", "", "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b", false),
    ("key_is_field_prime", "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f", "", "0100000000000000000000000000000000000000000000000000000000000000ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff0f", false),
    ("key_all_ones", "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff", "", "01000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000", false),
];

const ARGON2ID: &[(&str, &str, i64, i64, i64, &str)] = &[
    ("70617373776f7264", "736f6d6573616c74", 8, 1, 1, "6b7a947d"),
    ("70617373776f7264", "736f6d6573616c74", 64, 3, 1, "b9e3bfda58fb95f1e1e479af4e01bfade5a0dba34d400a254f770462674169e6"),
    ("70617373776f7264", "736f6d6573616c74", 67, 2, 1, "9089ca15fe8998434420e8d4e9488bf6f10d220d1a1d5e9ff036953aba2264b9"),
    ("70617373776f7264", "736f6d6573616c74", 37, 1, 4, "8a9c1578599a1e56ac924ccf8ff0512a01e70ce95936f715d0315b07d014ec46"),
    ("70617373776f7264", "736f6d6573616c74", 75, 3, 4, "42d02976cbd988953747a9c312750082e57c472fd29fe3d622d3d3af03808dbaf6e373f4512636d9744dde6a884f0fc3fedcd69f8ce6c7b3513ee82818eea1a1"),
    ("70617373776f7264", "736f6d6573616c74", 32, 2, 1, "cd5f3e162d1aa83065400bb291dc93e617af50ac1bb220d80e14506a91a3e7f1351431647ecd8932c8bca6402f590eccb066caa54534a0520cbea7e0ead30863d5"),
    ("70617373776f7264", "736f6d6573616c74", 32, 2, 1, "6237de4ec5b5b98477c6f3f651fb8bb568091a89dccb92bf18f8fd157c14dadd1fb11041533ec2a2c0a5fef58896232eaf61ebdd159eef93ebfaaee055a1565e83b48a4bc2ac81684559e91572a4afc354f80a1046f8e12aefd76b879a2a31bf80eb09623bac3dc42d0a4d7202a6def3cf99dd154abdd11096532810eefaeb6f"),
    ("030a11181f262d343b424950575e656c737a01080f161d242b323940474e555c636a71787f060d141b222930373e454c535a61686f767d040b121920272e353c434a51585f666d747b020910171e252c333a41484f565d646b727900070e151c232a31383f464d545b626970777e050c131a21282f363d444b525960676e757c030a11181f262d343b424950575e656c737a01080f161d242b323940474e555c636a71787f060d141b222930373e454c535a61686f767d040b121920272e353c434a51585f666d74", "030a11181f262d343b424950575e656c737a81888f969da4abb2b9c0c7ced5dce3eaf1f8ff060d14", 256, 2, 3, "592983718eb344f20746843826a6b025af3b23e90bb9624aeb8b6bbd3af4ac6b86"),
];

const PRELUDE: &str = r#"
import std/crypto as crypto

fn unhex(hex: str) -> [u8] {
    return hex_decode(hex).unwrap_or([])
}

fn pattern(n: i64) -> [u8] {
    let mut out: [u8] = []
    for i in 0..n { out.push(u8((i * 7 + 3) % 256)) }
    return out
}

fn expect(name: str, good: bool) needs { io } {
    if not good { print("FAIL", name) }
}
"#;

fn suite(engines: &[Engine], helpers: &str, checks: &[String]) {
    let mut source = format!("{PRELUDE}{helpers}\nfn main() needs {{ io }} {{\n");
    for check in checks {
        source.push_str("    ");
        source.push_str(check);
        source.push('\n');
    }
    source.push_str("    print(\"done\")\n}\n");
    parity(engines, &source, "done\n");
}

#[test]
fn sha256_and_sha512_match_fips_180_4_at_every_block_boundary() {
    let sha256 = "fn sha256(n: i64, digest: str) needs { io } { expect(f\"sha256 {n}\", hex_encode(crypto.sha256_bytes(pattern(n))) == digest) }\n";
    let checks: Vec<_> = SHA.iter().map(|(n, short, _)| format!("sha256({n}, \"{short}\")"))
        .chain([
            "expect(\"abc\", crypto.sha256_hex(\"abc\") == \"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\")".into(),
            "expect(\"448\", crypto.sha256_hex(\"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq\") == \"248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1\")".into(),
        ]).collect();
    suite(&ALL, sha256, &checks);

    let sha512 = "fn sha512(n: i64, digest: str) needs { io } { expect(f\"sha512 {n}\", hex_encode(crypto.sha512_bytes(pattern(n))) == digest) }\n";
    let checks: Vec<_> = SHA.iter().map(|(n, _, long)| format!("sha512({n}, \"{long}\")"))
        .chain(["expect(\"abc\", crypto.sha512_hex(\"abc\") == \"ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f\")".into()])
        .collect();
    suite(&HOSTS, sha512, &checks);
}

#[test]
fn hmac_sha256_matches_rfc_4231_for_short_block_and_long_keys() {
    let helpers = r#"
fn rfc(key: str, msg: str, mac: str) needs { io } {
    expect("rfc4231 " + mac, hex_encode(crypto.hmac_sha256(unhex(key), unhex(msg))) == mac)
}
fn sized(key: i64, msg: i64, mac: str) needs { io } {
    let k = pattern(key)
    let m = pattern(msg)
    expect(f"hmac {key} {msg}", hex_encode(crypto.hmac_sha256(k, m)) == mac)
    expect(f"hmac inputs {key} {msg}", k == pattern(key) and m == pattern(msg))
}
"#;
    let checks: Vec<_> = HMAC_RFC4231.iter().map(|(k, m, mac)| format!("rfc(\"{k}\", \"{m}\", \"{mac}\")"))
        .chain(HMAC_KEY_LENGTHS.iter().map(|(k, m, mac)| format!("sized({k}, {m}, \"{mac}\")")))
        .chain(["expect(\"hex\", crypto.hmac_sha256_hex(\"Jefe\", \"what do ya want for nothing?\") == \"5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843\")".into()])
        .collect();
    suite(&ALL, helpers, &checks);
}

#[test]
fn ed25519_signs_rfc_8032_vectors_deterministically_and_keeps_its_inputs() {
    let helpers = r#"
fn vector(seed: str, key: str, message: [u8], wire: str) needs { io } {
    let secret = unhex(seed)
    let public = crypto.ed25519_public_key(secret).unwrap_or([])
    let first = crypto.ed25519_sign(secret, message).unwrap_or([])
    let second = crypto.ed25519_sign(secret, message).unwrap_or([])
    expect("public key " + key, hex_encode(public) == key)
    expect("signature " + key, hex_encode(first) == wire and first == second)
    expect("seed survives " + key, hex_encode(secret) == seed)
    expect("verify " + key, crypto.ed25519_verify(public, message, first))
}
"#;
    let mut checks: Vec<_> = ED25519.iter()
        .map(|(seed, key, msg, wire)| format!("vector(\"{seed}\", \"{key}\", unhex(\"{msg}\"), \"{wire}\")")).collect();
    checks.push("vector(\"f5e5767cf153319517630f226876b86c8160cc583bc013744c6bf255f5cc0ee5\", \"278117fc144c72340f67d0f2316e8386ceffbf2b2428c9c51fef7c597f1d426e\", pattern(1023), \"fbb5917a6059e4d3fd7ffed86740a66431a36225b2f27ac89fc662e625ac4e406c1b1b1830afd61f89bca731059963c2d48bacf6b1a5868ddbdde90cecc59409\")".into());
    for size in [0, 31, 33, 64] {
        checks.push(format!("expect(\"seed length {size}\", crypto.ed25519_public_key(pattern({size})) == Err(\"invalid ed25519 seed length\"))"));
        checks.push(format!("expect(\"sign length {size}\", crypto.ed25519_sign(pattern({size}), [u8(1)]) == Err(\"invalid ed25519 seed length\"))"));
    }
    suite(&ALL, helpers, &checks);
}

#[test]
fn ed25519_rejects_malleable_small_order_and_noncanonical_inputs() {
    let helpers = r#"
fn edge(name: str, key: str, msg: str, wire: str, valid: bool) needs { io } {
    expect(name, crypto.ed25519_verify(unhex(key), unhex(msg), unhex(wire)) == valid)
}
fn flips(key: str, msg: str, wire: str) needs { io } {
    let public = unhex(key)
    let message = unhex(msg)
    let signature = unhex(wire)
    expect("control", crypto.ed25519_verify(public, message, signature))
    for i in 0..64 {
        let mut bad = unhex(wire)
        bad[i] = bad[i] ^ u8(1 + i % 127)
        expect(f"signature byte {i}", not crypto.ed25519_verify(public, message, bad))
    }
    for i in 0..32 {
        let mut bad = unhex(key)
        bad[i] = bad[i] ^ u8(1 + i * 4)
        expect(f"key byte {i}", not crypto.ed25519_verify(bad, message, signature))
    }
    for i in 0..message.len() {
        let mut bad = unhex(msg)
        bad[i] = bad[i] ^ u8(128)
        expect(f"message byte {i}", not crypto.ed25519_verify(public, bad, signature))
    }
    for n in [0, 1, 31, 33, 64] { expect(f"key length {n}", not crypto.ed25519_verify(pattern(n), message, signature)) }
    for n in [0, 1, 32, 63, 65, 128] { expect(f"signature length {n}", not crypto.ed25519_verify(public, message, pattern(n))) }
    let mut long = unhex(msg)
    long.push(u8(0))
    expect("extended message", not crypto.ed25519_verify(public, long, signature))
}
"#;
    let mut checks: Vec<_> = ED25519_EDGES.iter()
        .map(|(name, key, msg, wire, valid)| format!("edge(\"{name}\", \"{key}\", \"{msg}\", \"{wire}\", {valid})")).collect();
    let (_, key, msg, wire) = ED25519[2];
    checks.push(format!("flips(\"{key}\", \"{msg}\", \"{wire}\")"));
    suite(&ALL, helpers, &checks);
}

#[test]
fn argon2id_matches_rfc_9106_and_independent_vectors_and_rejects_bad_parameters() {
    let helpers = r#"
fn hash(password: str, salt: str, m: i64, t: i64, p: i64, tag: str) needs { io } {
    let secret = bytes_to_str(unhex(password)).unwrap_or("")
    let s = unhex(salt)
    let want = unhex(tag)
    let name = f"argon2id m={m} t={t} p={p} n={want.len()}"
    expect(name, crypto.argon2id_hash(secret, s, m, t, p, want.len()) == Ok(want))
    expect(name + " true", crypto.argon2id_verify(secret, s, m, t, p, want) == Ok(true))
    expect(name + " wrong password", crypto.argon2id_verify(secret + "x", s, m, t, p, want) == Ok(false))
    for i in [0, want.len() / 2, want.len() - 1] {
        let mut bad = unhex(tag)
        bad[i] = bad[i] ^ u8(128)
        expect(name + f" bad tag {i}", crypto.argon2id_verify(secret, s, m, t, p, bad) == Ok(false))
    }
    expect(name + " inputs", hex_encode(s) == salt and hex_encode(want) == tag)
}
fn rfc() -> Result<str, str> {
    let secret = unhex("03".repeat(8))
    let data = unhex("04".repeat(12))
    let tag = crypto.argon2id_hash_ex(bytes_to_str(unhex("01".repeat(32)))?, unhex("02".repeat(16)), secret, data, 32, 3, 4, 32)?
    assert hex_encode(secret) == "03".repeat(8) and hex_encode(data) == "04".repeat(12)
    return Ok(hex_encode(tag))
}
fn refused(salt: i64, m: i64, t: i64, p: i64, n: i64) needs { io } {
    let name = f"refused salt={salt} m={m} t={t} p={p} n={n}"
    expect(name, crypto.argon2id_hash("pw", pattern(salt), m, t, p, n) == Err("invalid Argon2id parameters"))
}
"#;
    let mut checks: Vec<_> = ARGON2ID.iter()
        .map(|(pw, salt, m, t, p, tag)| format!("hash(\"{pw}\", \"{salt}\", {m}, {t}, {p}, \"{tag}\")")).collect();
    checks.push("expect(\"rfc9106\", rfc() == Ok(\"0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659\"))".into());
    for (salt, m, t, p, n) in [
        (7_i64, 32_i64, 1_i64, 1_i64, 32_i64), (0, 32, 1, 1, 32), (8, 7, 1, 1, 32), (8, 31, 1, 4, 32), (8, 0, 1, 1, 32), (8, -8, 1, 1, 32),
        (8, 32, 0, 1, 32), (8, 32, -1, 1, 32), (8, 32, 1, 0, 32), (8, 32, 1, -1, 32), (8, 32, 1, 1, 3), (8, 32, 1, 1, 0),
        (8, 4_294_967_304, 1, 1, 32), (8, 32, 4_294_967_297, 1, 32), (8, 32, 1, 4_294_967_297, 32), (8, 32, 1, 1, 4_294_967_328),
    ] {
        checks.push(format!("refused({salt}, {m}, {t}, {p}, {n})"));
    }
    checks.push("expect(\"short tag\", crypto.argon2id_verify(\"pw\", pattern(8), 32, 1, 1, pattern(3)) == Err(\"invalid Argon2id parameters\"))".into());
    suite(&HOSTS, helpers, &checks);
}

#[test]
fn const_time_eq_handles_empty_padding_and_every_block_edge() {
    let helpers = r#"
fn sweep() needs { io } {
    for n in [1, 2, 15, 16, 17, 31, 32, 33, 63, 64, 65, 127, 128, 129, 200] {
        let a = "x".repeat(n)
        expect(f"equal {n}", crypto.const_time_eq(a, "x".repeat(n)))
        for i in [0, n / 2, n - 1] {
            expect(f"differs {n} at {i}", not crypto.const_time_eq(a, "x".repeat(i) + "y" + "x".repeat(n - i - 1)))
        }
        expect(f"longer {n}", not crypto.const_time_eq(a, a + "x") and not crypto.const_time_eq(a + "x", a))
        expect(f"zero padded {n}", not crypto.const_time_eq(a, a + "\0") and not crypto.const_time_eq(a + "\0", a))
        expect(f"empty against {n}", not crypto.const_time_eq("", a) and not crypto.const_time_eq(a, ""))
    }
}
"#;
    suite(&ALL, helpers, &[
        "sweep()".into(),
        "expect(\"empty\", crypto.const_time_eq(\"\", \"\"))".into(),
        "expect(\"zero byte\", not crypto.const_time_eq(\"\", \"\\0\"))".into(),
        "expect(\"unicode\", crypto.const_time_eq(\"clé 🔑\", \"clé 🔑\") and not crypto.const_time_eq(\"clé\", \"cle\"))".into(),
    ]);
}

const EVERYTHING: &str = r#"
fn round(i: i64) -> Result<bool, str> {
    let seed = crypto.sha256_bytes(pattern(i))
    let message = pattern(i * 37)
    let public = crypto.ed25519_public_key(seed)?
    let signature = crypto.ed25519_sign(seed, message)?
    assert crypto.ed25519_verify(public, message, signature)
    assert not crypto.ed25519_verify(pattern(32), message, signature)
    assert not crypto.ed25519_verify(public, message, [])
    assert crypto.ed25519_sign([], message).is_err()
    assert crypto.sha512_bytes(message).len() == 64 and crypto.hmac_sha256(message, seed).len() == 32
    let tag = crypto.argon2id_hash_ex("password", seed, seed, message, 64, 1, 1 + i % 4, 16 + i)?
    assert tag.len() == 16 + i
    let plain = crypto.argon2id_hash("password", seed, 64, 1, 1 + i % 4, 16 + i)?
    assert crypto.argon2id_verify("password", seed, 64, 1, 1 + i % 4, plain)?
    assert not crypto.argon2id_verify("passwort", seed, 64, 1, 1 + i % 4, plain)?
    assert crypto.argon2id_hash("password", [], 64, 1, 1, 32).is_err()
    return Ok(crypto.const_time_eq(hex_encode(seed), hex_encode(crypto.sha256_bytes(pattern(i)))))
}
fn task(i: i64, done: chan<bool>) needs { async } {
    send(done, round(i) == Ok(true))
}
fn main() needs { io, async } {
    for i in 0..6 { assert round(i) == Ok(true) }
    let done: chan<bool> = chan(8)
    scope {
        for i in 0..8 { spawn task(i, done) }
    }
    for i in 0..8 { assert recv(done) }
    print("done")
}
"#;

#[test]
fn every_primitive_runs_on_small_fiber_stacks() {
    parity(&HOSTS, &format!("{PRELUDE}{EVERYTHING}"), "done\n");
}

#[test]
fn owasp_argon2id_stays_inside_the_login_budget() {
    let p = Project::new(r#"
import std/crypto as crypto

fn main() needs { clock, io } {
    let salt = str_to_bytes("somesalt")
    for i in 0..9 {
        let start = clock_us()
        let tag = crypto.argon2id_hash("password", salt, 19456, 2, 1, 32)
        let elapsed = clock_us() - start
        assert hex_encode(tag.unwrap_or([])) == "3cbd356a63f2794bb11bb1f4bc8af95fea87919bd69c79860465c562f87ccf61"
        print(elapsed)
    }
}
"#);
    let out = run(&mut p.prepare(Engine::Release).unwrap(), b"");
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let mut times: Vec<u64> = String::from_utf8(out.stdout).unwrap().lines().map(|n| n.parse().unwrap()).collect();
    assert_eq!(times.len(), 9);
    times.sort_unstable();
    eprintln!("argon2id m=19456 t=2 p=1 us median={} all={times:?}", times[4]);
    let limit = if std::env::var_os("MAGIC_BENCH_STRICT").is_some_and(|v| v == "1") { 80_000 } else { 500_000 };
    assert!(times[4] > 0 && times[4] < limit, "median {} us, limit {limit} us", times[4]);
}

#[cfg(target_os = "linux")]
mod linked {
    use super::*;
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::SystemTime;

    const HI: &str = "fn main() needs { io } {\n    print(\"hi\")\n}\n";
    const PREFIXES: [&str; 5] = ["yyjson_", "phr_", "crypto_", "br_sha", "br_hmac"];

    fn root() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR"))
    }

    fn vendor(file: &str) -> PathBuf {
        root().join("src/release_c/vendor").join(file)
    }

    fn words(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn pinned(files: &[(&str, &str)]) {
        for (file, digest) in files {
            let path = vendor(file);
            assert!(path.is_file(), "missing vendored file {}", path.display());
            let out = run(Command::new("sha256sum").arg(&path), b"");
            assert!(out.status.success(), "{out:?}");
            let actual = String::from_utf8(out.stdout).unwrap();
            assert_eq!(actual.split_whitespace().next(), Some(*digest), "{file} is not the pinned upstream file");
        }
    }

    fn attributed(facts: &[&str], license: &str) {
        let path = root().join("THIRD_PARTY_LICENSES.md");
        let text = words(&fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())));
        for fact in facts {
            assert!(text.contains(fact), "THIRD_PARTY_LICENSES.md does not mention {fact}");
        }
        assert!(text.contains(&words(license)), "THIRD_PARTY_LICENSES.md lacks the full license text");
    }

    fn compiler(p: &Project) -> Command {
        let mut cmd = p.magic("build");
        for key in ["MAGIC_CC_ARCH", "MAGIC_CC_FLAGS", "MAGIC_CC_LTO", "MAGIC_CC_SINGLE_TU", "MAGIC_CC_SHARDS"] {
            cmd.env_remove(key);
        }
        cmd
    }

    fn link(p: &Project, gear: &str, flags: &str) -> BTreeSet<String> {
        let map = p.0.join("link.map");
        let out = run(compiler(p)
            .env("MAGIC_CC_FLAGS", format!("-Wl,-Map={}{flags}", map.display()))
            .args([gear, "main.mg", "-o", "app"]), b"");
        assert!(out.status.success(), "{out:?}");
        fs::read_to_string(map).unwrap().split_whitespace()
            .filter(|word| PREFIXES.iter().any(|prefix| word.starts_with(prefix)))
            .map(str::to_owned)
            .collect()
    }

    fn hi_stays_tiny() {
        let p = Project::new(HI);
        for gear in ["--dev", "--release"] {
            let symbols = link(&p, gear, "");
            assert!(symbols.is_empty(), "{gear} hi links {symbols:?}");
        }
        let out = run(compiler(&p).args(["--release", "main.mg", "-o", "app"]), b"");
        assert!(out.status.success(), "{out:?}");
        let size = fs::metadata(p.0.join("app")).unwrap().len();
        assert!(size <= 25 * 1024, "hi is {size} bytes");
        exact(Engine::Release, &run(&mut Command::new(p.0.join("app")), b""), 0, "hi\n", "");
    }

    fn probe(p: &Project, include: &str, prelude: &str, functions: &[(&str, &str, &str, &str)]) -> String {
        let mut c = format!("#include <fcntl.h>\n#include <stddef.h>\n#include <stdint.h>\n#include <stdlib.h>\n#include <string.h>\n#include <unistd.h>\n{prelude}\n");
        c.push_str("static void hit(int *seen, const char *name) {\n    if (__atomic_exchange_n(seen, 1, __ATOMIC_SEQ_CST)) return;\n    int fd = open(getenv(\"MAGIC_PROBE\"), O_WRONLY | O_CREAT | O_APPEND, 0600);\n    if (fd < 0 || write(fd, name, strlen(name)) < 0 || write(fd, \"\\n\", 1) < 0) abort();\n    close(fd);\n}\n");
        for (name, result, params, args) in functions {
            let keep = if *result == "void" { "" } else { "return " };
            c.push_str(&format!("extern {result} __real_{name}({params});\n{result} __wrap_{name}({params}) {{\n    static int seen;\n    hit(&seen, \"{name}\");\n    {keep}__real_{name}({args});\n}}\n"));
        }
        p.write("probe.c", &c);
        let out = run(Command::new("clang").current_dir(&p.0)
            .args(["-std=gnu11", "-O1", "-c", "probe.c", "-o", "probe.o", "-I"]).arg(vendor(include)), b"");
        assert!(out.status.success(), "{out:?}");
        let wraps: String = functions.iter().map(|f| format!(",--wrap={}", f.0)).collect();
        format!("{wraps},{}", p.0.join("probe.o").display())
    }

    fn hits(p: &Project) -> BTreeSet<String> {
        fs::read_to_string(p.0.join("hits")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    fn names(functions: &[(&str, &str, &str, &str)]) -> BTreeSet<String> {
        functions.iter().map(|f| f.0.to_owned()).collect()
    }

    fn vendor_objects(p: &Project) -> Vec<(String, SystemTime)> {
        let dir = p.0.join("cache/magic/build/obj");
        let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
        let mut found: Vec<_> = entries.map(|e| e.unwrap())
            .map(|e| (e.file_name().into_string().unwrap(), e.metadata().unwrap().modified().unwrap()))
            .filter(|(name, _)| name.starts_with("vendor-"))
            .collect();
        found.sort();
        found
    }

    fn cached_once(first: &str, second: &str, units: &[&str]) {
        let p = Project::new(HI);
        p.write("first.mg", first);
        p.write("second.mg", second);
        let build = |file: &str| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_magic"));
            for key in ["MAGIC_NO_CACHE", "MAGIC_CC_ARCH", "MAGIC_CC_FLAGS", "MAGIC_CC_LTO", "MAGIC_CC_SINGLE_TU", "MAGIC_CC_SHARDS"] {
                cmd.env_remove(key);
            }
            let out = run(cmd.current_dir(&p.0).env("XDG_CACHE_HOME", p.0.join("cache"))
                .args(["build", "--release", file, "-o", "cached"]), b"");
            assert!(out.status.success(), "{file} {out:?}");
        };
        build("main.mg");
        assert_eq!(vendor_objects(&p), [], "hi compiled a vendor object");
        build("first.mg");
        let objects = vendor_objects(&p);
        for unit in units {
            let prefix = format!("vendor-{unit}-");
            let count = objects.iter().filter(|(name, _)| {
                name.strip_prefix(&prefix)
                    .and_then(|rest| rest.strip_suffix(".o"))
                    .is_some_and(|key| !key.is_empty() && !key.contains('-'))
            }).count();
            assert_eq!(count, 1, "{unit} in {objects:?}");
        }
        assert_eq!(objects.len(), units.len(), "unrelated vendor objects: {objects:?}");
        build("second.mg");
        assert_eq!(vendor_objects(&p), objects, "vendor objects were rebuilt for a second program");
        run(Command::new(p.0.join("cached")).current_dir(&p.0), b"");
    }

    fn sanitized(p: &Project) -> Command {
        let out = run(compiler(p)
            .env("MAGIC_CC_SINGLE_TU", "1")
            .env("MAGIC_CC_FLAGS", "-fsanitize=address -fno-omit-frame-pointer")
            .args(["--release", "main.mg", "-o", "sanitized"]), b"");
        assert!(out.status.success(), "{out:?}");
        assert!(fs::read(p.0.join("sanitized")).unwrap().windows(11).any(|w| w == b"__asan_init"));
        let mut cmd = Command::new(p.0.join("sanitized"));
        cmd.current_dir(&p.0)
            .env("ASAN_OPTIONS", "detect_leaks=1:halt_on_error=1")
            .env("LSAN_OPTIONS", "exitcode=23");
        cmd
    }

    const FUNCTIONS: &[(&str, &str, &str, &str)] = &[
        ("crypto_ed25519_key_pair", "void", "uint8_t *a, uint8_t *b, uint8_t *c", "a, b, c"),
        ("crypto_ed25519_sign", "void", "uint8_t *a, const uint8_t *b, const uint8_t *c, size_t n", "a, b, c, n"),
        ("crypto_ed25519_check", "int", "const uint8_t *a, const uint8_t *b, const uint8_t *c, size_t n", "a, b, c, n"),
        ("crypto_sha512", "void", "uint8_t *a, const uint8_t *b, size_t n", "a, b, n"),
        ("crypto_argon2", "void", "uint8_t *a, uint32_t n, void *w, crypto_argon2_config c, crypto_argon2_inputs i, crypto_argon2_extras e", "a, n, w, c, i, e"),
        ("crypto_verify64", "int", "const uint8_t *a, const uint8_t *b", "a, b"),
        ("crypto_wipe", "void", "void *a, size_t n", "a, n"),
        ("br_sha256_init", "void", "void *a", "a"),
        ("br_sha224_update", "void", "void *a, const void *b, size_t n", "a, b, n"),
        ("br_sha256_out", "void", "const void *a, void *b", "a, b"),
        ("br_hmac_key_init", "void", "void *a, const void *b, const void *c, size_t n", "a, b, c, n"),
        ("br_hmac_init", "void", "void *a, const void *b, size_t n", "a, b, n"),
        ("br_hmac_update", "void", "void *a, const void *b, size_t n", "a, b, n"),
        ("br_hmac_out", "size_t", "const void *a, void *b", "a, b"),
    ];

    #[test]
    fn upstream_sources_are_pinned_and_attributed() {
        pinned(&[
            ("monocypher/monocypher.h", "fcaf6ed771358bb4f40fba016f6518ae86ec02b1b877d2cc35ad92d3a26fd7b3"),
            ("monocypher/monocypher.c", "f1f838cdd483bdebe0df0ff5c5ed60535e496f769c6a2f933ac4c0b114207123"),
            ("monocypher/monocypher-ed25519.h", "3a3035181f991a158d0e1c7567258f0bae8ba0f1f23c5512b4a1db1b3c9730ce"),
            ("monocypher/monocypher-ed25519.c", "ce0d2f8e32ca8f66398ba5b3456cc74327c3eff14e7b950ce7d57be9025cc453"),
            ("monocypher/LICENCE.md", "a5781770269d2516e52ba4863f790c10a16da4089a1e81823aee19ff1e9026b0"),
            ("bearssl/sha2small.c", "9e54f88610a5cc3adc92ab5a91cd21989695566d792a439c84ff176e5c6c0b0f"),
            ("bearssl/hmac.c", "2c10c0e19dbfc168acd8493e555b0fdbcca37491cde049007d62bdae6f9ef4ee"),
            ("bearssl/LICENSE.txt", "771bf18c8633ea69ec9b07d2e604c4b99b7bef41b0f5ce6385d24df4448f61ca"),
        ]);
        attributed(&["Monocypher", "4.0.3", "CC-0", "LoupVaillant/Monocypher"], &fs::read_to_string(vendor("monocypher/LICENCE.md")).unwrap());
        attributed(&["BearSSL", "0.6", "sha2small.c", "hmac.c"], &fs::read_to_string(vendor("bearssl/LICENSE.txt")).unwrap());
    }

    #[test]
    fn crypto_programs_call_the_vendored_primitives_and_hi_does_not_link_them() {
        hi_stays_tiny();
        let p = Project::new(&format!("{PRELUDE}{EVERYTHING}"));
        let flags = probe(&p, "monocypher", "#include \"monocypher.h\"", FUNCTIONS);
        for gear in ["--dev", "--release"] {
            let symbols = link(&p, gear, &flags);
            assert!(symbols.is_superset(&names(FUNCTIONS)), "{gear} {symbols:?}");
            assert!(!symbols.iter().any(|s| s.starts_with("yyjson_") || s.starts_with("phr_")), "{gear} {symbols:?}");
            let _ = fs::remove_file(p.0.join("hits"));
            let out = run(Command::new(p.0.join("app")).env("MAGIC_PROBE", p.0.join("hits")), b"");
            exact(Engine::Release, &out, 0, "done\n", "");
            assert_eq!(hits(&p), names(FUNCTIONS), "{gear} bypasses a vendored primitive");
        }
    }

    #[test]
    fn cached_vendor_objects_are_reused_between_programs() {
        let program = |tail: &str| format!("import std/crypto as crypto\nfn main() needs {{ io }} {{\n    print(crypto.sha256_hex(\"a\"), crypto.argon2id_hash(\"p\", str_to_bytes(\"somesalt\"), 8, 1, 1, 4).is_ok(), crypto.ed25519_public_key([]).is_err(){tail})\n}}\n");
        cached_once(&program(""), &program(", 2"), &["bearssl-hmac", "bearssl-sha2small", "monocypher", "monocypher-ed25519"]);
    }

    #[test]
    fn every_primitive_is_clean_under_address_and_leak_sanitizers() {
        let p = Project::new(&format!("{PRELUDE}{EVERYTHING}"));
        exact(Engine::Release, &run(&mut sanitized(&p), b""), 0, "done\n", "");
    }
}
